"""Reproducible wire-bytes benchmark fixture for Pantheon (GPUI) <-> Hermes Gateway.

Runs a real Hermes gateway daemon with an isolated temp home, realistic seeded
sessions (120 stored chats, 30 cron runs, 20 archived chats, plus small/medium/large
sessions with realistic tool calls and outputs), a deterministic streaming mock model
(emitting reasoning + tool call + streamed assistant markdown), and a transparent
TCP byte-counting proxy measuring exact on-the-wire TX/RX bytes per workflow phase.
"""
import asyncio
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import sys
import threading
import time
from typing import Any, cast
from urllib.parse import urlsplit

# BENCH_GATEWAY_TREE runs another checkout's gateway (a mixed-version pair: this client, that backend).
ROOT = Path(os.environ.get('BENCH_GATEWAY_TREE') or Path(__file__).resolve().parents[3]).resolve()  # health: allow HX005 -- a one-shot bench process; the gateway tree must be on sys.path before the imports below
sys.path.insert(0, str(ROOT))

import httpx
import jwt
from cryptography.hazmat.primitives.asymmetric import rsa

from agent.memory_provider import spawn_context_thread
from tests.gateway.fixtures.hosted_auth_probe import OIDC
from tests.gateway.fixtures.local_recovery_probe import child_env, daemon


class AutomaticOIDC(OIDC):
    def do_GET(self):
        if self.path.startswith('/authorize?'):
            self.path += '&subject=alice'
        super().do_GET()


_STREAM_CHUNKS = [
    f"Paragraph {i // 10 + 1}: Analyzing the wire protocol framing, JSON envelope overhead, "
    f"and compression behavior across session resume, listing, and live streaming chunk {i}. "
    for i in range(60)
]

_REASONING_CHUNKS = [
    f"Thinking step {i}: checking gateway framing and transcript projection details. "
    for i in range(20)
]


class OIDCServer(ThreadingHTTPServer):
    issuer: str
    key: Any
    jwk: dict
    codes: dict
    logins: list


class ModelServer(ThreadingHTTPServer):
    calls: int
    sample_file: Path


class BenchmarkStreamingModel(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        model = cast(ModelServer, self.server)
        model.calls += 1
        messages = body.get('messages', [])
        tools = body.get('tools') or []
        has_tool_result = any(m.get('role') == 'tool' for m in messages[-3:])
        can_call_read_file = any(
            isinstance(t, dict) and t.get('function', {}).get('name') == 'read_file'
            for t in tools
        )

        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream' if body.get('stream') else 'application/json')
        self.end_headers()
        try:
            if body.get('stream'):
                if can_call_read_file and not has_tool_result:
                    # Emit reasoning then a realistic read_file tool call
                    for chunk in _REASONING_CHUNKS[:10]:
                        frame = {
                            'id': 'bench-tool-1',
                            'choices': [{'index': 0, 'delta': {'role': 'assistant', 'reasoning_content': chunk}, 'finish_reason': None}],
                        }
                        self.wfile.write(('data: ' + json.dumps(frame) + '\n\n').encode())
                        self.wfile.flush()
                        time.sleep(0.004)
                    args_str = json.dumps({'path': str(model.sample_file)})
                    tc_frame = {
                        'id': 'bench-tool-1',
                        'choices': [{
                            'index': 0,
                            'delta': {
                                'role': 'assistant',
                                'tool_calls': [{
                                    'index': 0,
                                    'id': 'call_bench_read_1',
                                    'type': 'function',
                                    'function': {'name': 'read_file', 'arguments': args_str},
                                }],
                            },
                            'finish_reason': None,
                        }],
                    }
                    self.wfile.write(('data: ' + json.dumps(tc_frame) + '\n\n').encode())
                    self.wfile.flush()
                    final = {
                        'id': 'bench-tool-1',
                        'choices': [{'index': 0, 'delta': {}, 'finish_reason': 'tool_calls'}],
                        'usage': {'prompt_tokens': 1200, 'completion_tokens': 120, 'total_tokens': 1320},
                    }
                    self.wfile.write(('data: ' + json.dumps(final) + '\n\ndata: [DONE]\n\n').encode())
                    self.wfile.flush()
                    return

                # Final assistant response: reasoning + 60 text chunks
                for chunk in _REASONING_CHUNKS[10:]:
                    frame = {
                        'id': 'bench-final',
                        'choices': [{'index': 0, 'delta': {'role': 'assistant', 'reasoning_content': chunk}, 'finish_reason': None}],
                    }
                    self.wfile.write(('data: ' + json.dumps(frame) + '\n\n').encode())
                    self.wfile.flush()
                    time.sleep(0.004)
                for chunk in _STREAM_CHUNKS:
                    frame = {
                        'id': 'bench-final',
                        'choices': [{'index': 0, 'delta': {'role': 'assistant', 'content': chunk}, 'finish_reason': None}],
                    }
                    self.wfile.write(('data: ' + json.dumps(frame) + '\n\n').encode())
                    self.wfile.flush()
                    time.sleep(0.004)
                final = {
                    'id': 'bench-final',
                    'choices': [{'index': 0, 'delta': {}, 'finish_reason': 'stop'}],
                    'usage': {'prompt_tokens': 2400, 'completion_tokens': 900, 'total_tokens': 3300},
                }
                self.wfile.write(('data: ' + json.dumps(final) + '\n\ndata: [DONE]\n\n').encode())
                self.wfile.flush()
            else:
                text = ''.join(_STREAM_CHUNKS)
                self.wfile.write(json.dumps({
                    'id': 'bench-sync',
                    'choices': [{'index': 0, 'message': {'role': 'assistant', 'content': text}, 'finish_reason': 'stop'}],
                    'usage': {'prompt_tokens': 100, 'completion_tokens': 200, 'total_tokens': 300},
                }).encode())
        except (BrokenPipeError, ConnectionResetError):
            pass


class CountingFaultProxy:
    """Transparent TCP proxy that counts exact wire TX (client->gateway) and RX (gateway->client) bytes."""

    def __init__(self, host):
        self.loop = asyncio.new_event_loop()
        self.host = host
        self.target = None
        self.enabled = True
        self.writers = set()
        self.tx_bytes = 0
        self.rx_bytes = 0
        self.tx_writes = 0
        self.rx_writes = 0
        self.ready = threading.Event()
        self.thread = spawn_context_thread(self.run, name='wire-bench-proxy')
        self.thread.start()
        assert self.ready.wait(10)

    def run(self):
        asyncio.set_event_loop(self.loop)
        self.server = self.loop.run_until_complete(asyncio.start_server(self.accept, self.host, 0))
        self.port = self.server.sockets[0].getsockname()[1]
        self.ready.set()
        self.loop.run_forever()

    async def accept(self, reader, writer):
        if not self.enabled or not self.target:
            writer.close()
            return
        remote_reader, remote_writer = await asyncio.open_connection(*self.target)
        self.writers.update((writer, remote_writer))

        async def copy_c2s():
            while data := await reader.read(65536):
                self.tx_bytes += len(data)
                self.tx_writes += 1
                remote_writer.write(data)
                await remote_writer.drain()

        async def copy_s2c():
            while data := await remote_reader.read(65536):
                self.rx_bytes += len(data)
                self.rx_writes += 1
                writer.write(data)
                await writer.drain()

        tasks = [asyncio.create_task(copy_c2s()), asyncio.create_task(copy_s2c())]
        try:
            await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
            for stream in (writer, remote_writer):
                self.writers.discard(stream)
                stream.close()

    def stats(self):
        async def read():
            return {
                'tx_bytes': self.tx_bytes,
                'rx_bytes': self.rx_bytes,
                'total_bytes': self.tx_bytes + self.rx_bytes,
                'tx_writes': self.tx_writes,
                'rx_writes': self.rx_writes,
            }
        return asyncio.run_coroutine_threadsafe(read(), self.loop).result(5)

    def drop(self):
        async def close():
            self.enabled = False
            for writer in list(self.writers):
                writer.transport.abort()
        asyncio.run_coroutine_threadsafe(close(), self.loop).result(5)

    def restore(self):
        self.loop.call_soon_threadsafe(setattr, self, 'enabled', True)

    def close(self):
        self.drop()
        self.loop.call_soon_threadsafe(self.server.close)
        self.loop.call_soon_threadsafe(self.loop.stop)
        self.thread.join(5)


def _realistic_terminal_output(turn_idx: int) -> str:
    lines = [f"test_module_{turn_idx}::test_case_{j:02d} PASSED [ {(j + 1) * 2}% ]" for j in range(50)]
    lines.append(f"=== 50 passed in 1.{turn_idx % 9}2s ===")
    return "\n".join(lines)


def _realistic_file_output(turn_idx: int) -> str:
    lines = [
        f"{i:4d} | def process_gateway_frame_{turn_idx}_{i % 7}(payload: dict, seq: int) -> dict:"
        if i % 5 == 1 else
        f"{i:4d} |     # Handle canonical session framing, metadata projection, and wire validation for item {i}"
        for i in range(1, 95)
    ]
    return "\n".join(lines)


def _realistic_search_output(turn_idx: int) -> str:
    return "\n".join(
        f"gateway/session_module_{k % 12}.py:{100 + k * 7}:    return project_snapshot(authority, ref, seq={turn_idx})"
        for k in range(35)
    )


def _realistic_patch_output(turn_idx: int) -> str:
    return json.dumps({
        "ok": True,
        "file": f"gateway/module_{turn_idx % 8}.py",
        "diff": "\n".join([
            f"--- a/gateway/module_{turn_idx % 8}.py",
            f"+++ b/gateway/module_{turn_idx % 8}.py",
            "@@ -40,6 +40,12 @@ def dispatch_frame(frame):",
            "     if not frame:",
            "         return None",
            "+    # Optimize wire serialization and skip redundant fields",
            "+    compact = {k: v for k, v in frame.items() if v is not None}",
            "+    return compact",
        ] * 4),
    })


def _seed_transcript(db, sid: str, turns: int, with_tools: bool, base_ts: float):
    ts = base_ts
    for t in range(turns):
        ts += 10.0
        db.append_message(
            sid, 'user',
            f"Turn {t + 1}: Please inspect gateway/module_{t % 8}.py, run the test suite, and optimize the frame payload.",
            timestamp=ts,
        )
        if with_tools:
            # Tool 1: read_file (~8KB output)
            tc1_id = f"call_{sid}_{t}_read"
            tc2_id = f"call_{sid}_{t}_search"
            tc3_id = f"call_{sid}_{t}_term"
            tc4_id = f"call_{sid}_{t}_patch"
            ts += 1.0
            db.append_message(
                sid, 'assistant',
                f"I will inspect `gateway/module_{t % 8}.py` and search for callers before editing.",
                tool_calls=[
                    {'id': tc1_id, 'type': 'function', 'function': {'name': 'read_file', 'arguments': json.dumps({'path': f'gateway/module_{t % 8}.py', 'offset': 1, 'limit': 120})}},
                    {'id': tc2_id, 'type': 'function', 'function': {'name': 'search_files', 'arguments': json.dumps({'pattern': 'project_snapshot', 'path': 'gateway/'})}},
                ],
                reasoning=f"Let's check module_{t % 8}.py and see all call sites of project_snapshot so we keep backward compatibility across clients.",
                timestamp=ts,
            )
            ts += 0.5
            db.append_message(sid, 'tool', _realistic_file_output(t), tool_name='read_file', tool_call_id=tc1_id, timestamp=ts)
            ts += 0.5
            db.append_message(sid, 'tool', _realistic_search_output(t), tool_name='search_files', tool_call_id=tc2_id, timestamp=ts)
            ts += 1.0
            db.append_message(
                sid, 'assistant',
                f"Applying the targeted optimization to `gateway/module_{t % 8}.py` and running tests.",
                tool_calls=[
                    {'id': tc4_id, 'type': 'function', 'function': {'name': 'patch', 'arguments': json.dumps({'path': f'gateway/module_{t % 8}.py', 'old_string': 'return frame', 'new_string': 'return compact'})}},
                    {'id': tc3_id, 'type': 'function', 'function': {'name': 'terminal', 'arguments': json.dumps({'command': f'pytest tests/gateway/test_module_{t % 8}.py'})}},
                ],
                timestamp=ts,
            )
            ts += 0.5
            db.append_message(sid, 'tool', _realistic_patch_output(t), tool_name='patch', tool_call_id=tc4_id, timestamp=ts)
            ts += 0.5
            db.append_message(sid, 'tool', _realistic_terminal_output(t), tool_name='terminal', tool_call_id=tc3_id, timestamp=ts)
            if t % 3 == 0:
                # Artifact-bearing rows (a deliverable, failing every other time, and a MEDIA: chart) so
                # the bench's lossless check covers what the artifact panel reads from raw rows.
                tc5_id, tc6_id = f"call_{sid}_{t}_deliverable", f"call_{sid}_{t}_chart"
                ts += 1.0
                db.append_message(
                    sid, 'assistant', "Publishing the metric and rendering the chart.",
                    tool_calls=[
                        {'id': tc5_id, 'type': 'function', 'function': {'name': 'deliverable', 'arguments': json.dumps(
                            {'id': f'metric-{t}', 'label': f'Wire bytes turn {t}', 'value': 90 + t % 10, 'unit': '%', 'status': 'done'})}},
                        {'id': tc6_id, 'type': 'function', 'function': {'name': 'terminal', 'arguments': json.dumps({'command': 'python plot.py'})}},
                    ],
                    timestamp=ts,
                )
                ts += 0.5
                db.append_message(sid, 'tool', json.dumps({'ok': t % 6 != 0}), tool_name='deliverable', tool_call_id=tc5_id, timestamp=ts)
                ts += 0.5
                db.append_message(sid, 'tool', _realistic_terminal_output(t) + f"\nMEDIA:/srv/charts/wire-chart-{t}.png", tool_name='terminal',
                                  tool_call_id=tc6_id, timestamp=ts)

        ts += 2.0
        db.append_message(
            sid, 'assistant',
            (
                f"Completed turn {t + 1} for `gateway/module_{t % 8}.py`.\n\n"
                f"```python\n"
                f"def optimize_turn_{t}(payload: dict) -> dict:\n"
                f"    return {{k: v for k, v in payload.items() if v is not None}}\n"
                f"```\n\n"
                f"All 50 tests in `tests/gateway/test_module_{t % 8}.py` passed without regressions."
            ),
            reasoning=f"Verified the diff and confirmed all tests pass for turn {t + 1}.",
            timestamp=ts,
        )


def seed_benchmark_home(home: Path):
    from gateway.owner_identity import host_owner_subject
    from hermes_state import SessionDB
    from hermes_cli import projects_db as pdb

    owner = host_owner_subject()
    now = time.time() - 3600 * 48

    # Create 5 realistic projects
    project_ids = []
    with pdb.connect_closing(home / 'projects.db') as conn:
        for i, (name, color) in enumerate([
            ('Pantheon GPUI', '#4f9dff'),
            ('Hermes Gateway', '#34c38f'),
            ('Wire Protocol', '#f5a524'),
            ('Model Routing', '#a78bfa'),
            ('Infrastructure', '#f25f7a'),
        ]):
            pid = pdb.create_project(conn, name=name, color=color, instructions=f"Focus on {name} architecture and tests.")
            project_ids.append(pid)

    import sqlite3
    db = SessionDB(home / 'state.db')
    project_updates = []
    archived_ids = []

    # Seed 120 stored chat sessions
    for idx in range(120):
        sid = f'bench-chat-{idx:03d}'
        source = ('gui', 'desktop', 'cli')[idx % 3]
        db.create_session(sid, source, user_id=owner, model='remote-fixture')
        db.append_message(sid, 'user', f'Investigate performance and protocol layout for task #{idx}: reducing wire overhead on session sync', timestamp=now + idx * 60)
        db.append_message(sid, 'assistant', f'Here is the complete analysis for task #{idx} covering JSON framing, caching, and transport compression.', timestamp=now + idx * 60 + 5)
        db.set_session_title(sid, f'Wire optimization study #{idx:03d} — gateway transport')
        project_updates.append((project_ids[idx % len(project_ids)], sid))

    # Seed 20 archived chats
    for idx in range(20):
        sid = f'bench-archived-{idx:03d}'
        db.create_session(sid, 'gui', user_id=owner, model='remote-fixture')
        db.append_message(sid, 'user', f'Archived investigation #{idx}', timestamp=now - 86400 + idx * 60)
        db.append_message(sid, 'assistant', f'Archived summary #{idx}.', timestamp=now - 86400 + idx * 60 + 5)
        db.set_session_title(sid, f'Archived chat #{idx:03d}')
        archived_ids.append((sid,))

    # Seed 30 cron runs (should be filtered out by chats_only=true)
    for idx in range(30):
        sid = f'bench-cron-{idx:03d}'
        db.create_session(sid, 'cron', user_id='cron-owner', model='remote-fixture')
        db.append_message(sid, 'user', f'Scheduled check #{idx}', timestamp=now + 10000 + idx * 10)
        db.append_message(sid, 'assistant', 'OK', timestamp=now + 10000 + idx * 10 + 1)
        db.set_session_title(sid, f'Cron run #{idx:03d}')

    # Seed 3 benchmark target sessions: small (10 msgs), medium (~66 msgs), large (~240 msgs)
    db.create_session('bench-small', 'gui', user_id=owner, model='remote-fixture')
    _seed_transcript(db, 'bench-small', turns=5, with_tools=False, base_ts=now + 20000)
    db.set_session_title('bench-small', 'Benchmark Small Session (10 msgs)')

    db.create_session('bench-medium', 'gui', user_id=owner, model='remote-fixture')
    _seed_transcript(db, 'bench-medium', turns=9, with_tools=True, base_ts=now + 25000)
    db.set_session_title('bench-medium', 'Benchmark Medium Session (~72 msgs)')

    db.create_session('bench-large', 'gui', user_id=owner, model='remote-fixture')
    _seed_transcript(db, 'bench-large', turns=30, with_tools=True, base_ts=now + 30000)
    db.set_session_title('bench-large', 'Benchmark Large Session (~240 msgs)')
    project_updates.extend([(project_ids[0], 'bench-small'), (project_ids[0], 'bench-medium'), (project_ids[0], 'bench-large')])
    db.close()

    with sqlite3.connect(home / 'state.db') as conn:  # health: allow HX015 -- offline benchmark fixture seeding before daemon startup
        conn.executemany("UPDATE sessions SET project_id = ? WHERE id = ?", project_updates)
        conn.executemany("UPDATE sessions SET archived = 1 WHERE id = ?", archived_ids)
        conn.commit()


def emit(value):
    print(json.dumps(value), flush=True)


def main():
    private = Path(sys.argv[1]).resolve()
    private.mkdir(parents=True, exist_ok=True)
    home, user = private / 'hermes', private / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()

    # Sample file for live tool call during Phase 4
    sample_file = home / 'sample_gateway.py'
    sample_file.write_text(_realistic_file_output(99), encoding='utf-8')

    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as route:
        route.connect(('192.0.2.1', 9))
        host = route.getsockname()[0]
    if host.startswith('127.'):
        raise RuntimeError('fixture requires an isolated reachable interface address')

    proxy = CountingFaultProxy(host)
    base = f'http://{host}:{proxy.port}'

    oidc = OIDCServer(('127.0.0.1', 0), AutomaticOIDC)
    oidc.issuer = f'http://127.0.0.1:{oidc.server_port}'
    oidc.key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    oidc.jwk = json.loads(jwt.algorithms.RSAAlgorithm.to_jwk(oidc.key.public_key()))
    oidc.jwk.update(kid='room-key', use='sig', alg='RS256')
    oidc.codes, oidc.logins = {}, []

    model = ModelServer(('127.0.0.1', 0), BenchmarkStreamingModel)
    model.calls = 0
    model.sample_file = sample_file

    for srv in (oidc, model):
        spawn_context_thread(srv.serve_forever, name='wire-bench-http').start()

    model_base = f'http://127.0.0.1:{model.server_port}/v1'
    dashboard: dict[str, Any] = {'public_url': base, 'oauth': {'self_hosted': {'issuer': oidc.issuer, 'client_id': 'room-fixture'}}}
    # BENCH_WIRE_COMPRESSION=0 makes the gateway refuse deflate-stream (the payload-only measurement).
    if os.environ.get('BENCH_WIRE_COMPRESSION') == '0':
        dashboard['ws_wire_compression'] = False
    config = {
        'dashboard': dashboard,
        'model': {'provider': 'custom', 'default': 'remote-fixture', 'base_url': model_base},
        'auxiliary': {'title_generation': {'enabled': False}},
        'platform_toolsets': {'gui': ['file']},
        'terminal': {'cwd': str(home)},
    }
    (home / 'config.yaml').write_text(json.dumps(config), encoding='utf-8')
    env = child_env() | dict(
        HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home),
        PYTHONPATH=str(ROOT), OPENAI_API_KEY='bench-fixture-only',
        OPENAI_BASE_URL=model_base, PYTHONUNBUFFERED='1',
    )


    def browser(url):
        with httpx.Client(follow_redirects=True, trust_env=False, timeout=20) as client:
            response = client.get(url)
            assert response.status_code == 200

    seed_benchmark_home(home)

    try:
        with daemon(ROOT, home, env, barrier=False) as (_, descriptor):
            target = urlsplit(descriptor['api_origin'])
            proxy.target = target.hostname, target.port
            emit({'ready': True, 'base': base, 'home': str(home)})
            for line in sys.stdin:
                command = json.loads(line)
                if 'open' in command:
                    spawn_context_thread(browser, name='wire-bench-browser', args=(command['open'],)).start()
                elif command.get('command') == 'stats':
                    emit(proxy.stats())
                elif command.get('command') == 'drop':
                    proxy.drop()
                    emit({'dropped': True})
                elif command.get('command') == 'restore':
                    proxy.restore()
                    emit({'restored': True})
                elif command.get('command') == 'stop':
                    break
    finally:
        proxy.close()
        for srv in (oidc, model):
            srv.shutdown()
            srv.server_close()


if __name__ == '__main__':
    main()
