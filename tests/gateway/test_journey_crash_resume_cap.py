"""Journey: a turn that dies with the gateway every time is continued a bounded number of times, then closed.

Real daemons on one home, each killed with SIGKILL while the same turn waits on the model. Every boot may
continue the turn until ``MAX_ATTEMPTS``; the loss after that closes with a notice and the message queued
behind it runs.
"""
import asyncio
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import threading

import pytest

from gateway.session_restart_resume import MAX_ATTEMPTS, REQUEST_PREFIX
from tests.gateway.fixtures.local_recovery_probe import child_env, daemon, rpc, websocket
from tests.waiting import async_wait_until


class NeverAnswers(BaseHTTPRequestHandler):
    """Records each chat request and holds it open until the test ends; anything else (a probe) gets a 404."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        if 'messages' not in body:
            self.send_error(404)
            return
        self.server.asked.append(next((str(m.get('content')) for m in reversed(body['messages'])
                                       if m['role'] == 'user'), ''))
        self.server.release.wait(180)


@pytest.mark.platforms('linux')
def test_a_turn_that_keeps_dying_with_the_gateway_is_not_resumed_forever(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    peer = ThreadingHTTPServer(('127.0.0.1', 0), NeverAnswers)
    peer.daemon_threads = True
    peer.asked, peer.release = [], threading.Event()
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    url = f'http://127.0.0.1:{peer.server_port}/v1'
    (home / 'config.yaml').write_text(json.dumps({
        'gateway': {'multiplex_profiles': False},
        'model': {'provider': 'custom', 'default': 'crash-model', 'base_url': url},
        'auxiliary': {'title_generation': {'enabled': False}}, 'terminal': {'cwd': str(home)}}))
    env = child_env()
    env.update(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(root),
               OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=url, PYTHONUNBUFFERED='1')

    def rows():
        with closing(sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True)) as db:
            return [tuple(row) for row in db.execute(
                'SELECT request_id,status,outcome FROM session_admissions ORDER BY rowid')]

    def continuations():
        return [row for row in rows() if row[0].startswith(REQUEST_PREFIX)]

    async def submit(desc):
        async with websocket(home, desc) as ws:
            made = await rpc(ws, 'session.create', source='cli', request_id='crash', cwd=str(home),
                             model='crash-model', provider='custom', base_url=url, toolsets=[])
            sid = made['result']['session_id']
            for name in ('KILLS_THE_GATEWAY', 'FOLLOWER'):
                reply = await rpc(ws, 'prompt.submit', session_id=sid, input_id=name, text=name, queued=True)
                assert 'result' in reply, reply
        return sid

    async def pending(desc, sid):
        async with websocket(home, desc) as ws:
            return (await rpc(ws, 'session.resume', session_id=sid))['result']['pending']

    async def model_calls(count):
        await async_wait_until(lambda: len(peer.asked) >= count, timeout=60, interval=.05, what=f'model call {count}')

    try:
        for boot in range(MAX_ATTEMPTS + 1):
            with daemon(root, home, env, barrier=False) as (owner, desc):
                if boot == 0:
                    sid = asyncio.run(submit(desc))
                asyncio.run(model_calls(boot + 1))
                assert len(continuations()) == boot, rows()
                owner.kill()
                owner.wait(10)
        with daemon(root, home, env, barrier=False) as (_, desc):  # the boot that gives up and lets the queue go on
            asyncio.run(model_calls(MAX_ATTEMPTS + 2))
            assert [row['status'] for row in asyncio.run(pending(desc, sid))] == ['started']
        assert len(continuations()) == MAX_ATTEMPTS and continuations()[-1][1:] == ('terminal', 'interrupted'), rows()
        assert len(peer.asked) == MAX_ATTEMPTS + 2, peer.asked
        assert all(text.endswith('KILLS_THE_GATEWAY') for text in peer.asked[:-1]), peer.asked
        assert peer.asked[-1].endswith('FOLLOWER'), peer.asked
    finally:
        peer.release.set()
        peer.shutdown()
        peer.server_close()
