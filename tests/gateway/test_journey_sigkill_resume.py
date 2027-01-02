"""Journey: the gateway is SIGKILLed with live work, and the next process cannot run turns at first.

The 2026-12-15 outage, replayed on a disposable home: a hard kill settles nothing, so every running
admission comes back ``unknown``. The next process boots on a config whose provider does not
resolve, then the config is fixed while it runs. Real daemons, real SQLite, loopback model.

* ``stream``: killed mid-stream (no tool call pending). It resumes on its own, waits while the
  backend cannot run turns (its queued follower waits behind it, unrun and unfailed), then
  finishes once the provider resolves; the follower runs after it, exactly once.
* ``tool``: killed inside a ``terminal`` command whose result was never recorded. It stays
  ``unknown`` for a person to review; the command is never re-run.
* ``idle``: a finished chat gets no new turn.
* ``stopped``: a person stopped it just before the kill; it stays stopped, its follower held.
* ``child``: a Home-dispatched task killed mid-stream continues, and Home reports its real
  outcome rather than "could not be confirmed".
"""
import asyncio
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import threading
import uuid

import pytest

from tests.gateway.fixtures.local_recovery_probe import child_env, daemon, rpc, websocket
from tests.waiting import async_wait_until

NOTE = 'interrupted by a Hermes backend restart'


class Model(BaseHTTPRequestHandler):
    """``SLOW`` (or a Home task brief naming ``CHILD_SLOW``) streams one chunk and hangs until the
    test ends; a restart continuation (it carries ``NOTE``) answers ``ACK_RESUMED``; ``RUN_TOOL``
    calls the long command once; ``DISPATCH`` calls the Home dispatch tool once."""

    def log_message(self, *args):
        pass

    def _send(self, message, stream):
        finish = 'tool_calls' if message.get('tool_calls') else 'stop'
        frame = {'id': 'local', 'model': 'resume-model', 'choices': [{'index': 0, 'delta': message, 'finish_reason': finish}],
                 'usage': {'prompt_tokens': 1, 'completion_tokens': 1, 'total_tokens': 2}}
        if stream:
            payload, kind = ('data: ' + json.dumps(frame) + '\n\ndata: [DONE]\n\n').encode(), 'text/event-stream'
        else:
            frame['choices'][0]['message'] = frame['choices'][0].pop('delta')
            payload, kind = json.dumps(frame).encode(), 'application/json'
        self.send_response(200)
        self.send_header('Content-Type', kind)
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def _hang(self):
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        chunk = {'id': 'local', 'model': 'resume-model',
                 'choices': [{'index': 0, 'delta': {'role': 'assistant', 'content': 'Working on it'}, 'finish_reason': None}]}
        self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
        self.wfile.flush()
        self.server.streaming.append(self.server.current)
        self.server.release.wait(300)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = body.get('messages', [])
        last = messages[-1] if messages else {}
        text = str(next((m.get('content', '') for m in reversed(messages) if m['role'] == 'user'), ''))
        after_tool = last.get('role') == 'tool'
        self.server.current = text
        self.server.requests.append({'text': text, 'after_tool': after_tool})
        stream = bool(body.get('stream'))
        try:
            if NOTE in text and not after_tool:
                return self._send({'role': 'assistant', 'content': 'ACK_RESUMED'}, stream)
            if not after_tool and (text.endswith('SLOW') or 'CHILD_SLOW' in text):
                return self._hang()
            call = None
            if not after_tool and text.endswith('RUN_TOOL'):
                call = ('terminal', {'command': self.server.command})
            elif not after_tool and 'DISPATCH' in text.splitlines():  # Home adds its context around the ask
                call = ('home_dispatch', {'title': 'Child task', 'brief': 'Run CHILD_SLOW for the journey.'})
            if call:
                return self._send({'role': 'assistant', 'content': None, 'tool_calls': [{
                    'index': 0, 'id': f'call_{len(self.server.requests)}', 'type': 'function',
                    'function': {'name': call[0], 'arguments': json.dumps(call[1])}}]}, stream)
            return self._send({'role': 'assistant', 'content': 'ACK_' + text.rsplit('\n', 1)[-1][:40]}, stream)
        except (BrokenPipeError, ConnectionResetError):
            pass


@pytest.mark.platforms('linux')
def test_sigkill_then_unhealthy_backend_resumes_safe_work_and_asks_about_the_rest(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    ran = home / 'ran.log'
    marker = 'journey-' + uuid.uuid4().hex[:12]
    peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    peer.daemon_threads, peer.block_on_close = True, False
    peer.requests, peer.streaming, peer.current, peer.release = [], [], '', threading.Event()
    peer.command = f'echo started >> {ran}; python3 -c "import time; time.sleep(900)" # {marker}; echo finished >> {ran}'
    thread = threading.Thread(target=peer.serve_forever, daemon=True)
    thread.start()
    url = f'http://127.0.0.1:{peer.server_port}/v1'
    # A named provider: the chats pin it, so a release that lost it cannot run their turns.
    healthy = {'provider': 'journey', 'default': 'resume-model'}
    providers = {'journey': {'base_url': url, 'api_key': 'loopback-only'}}
    config = {'providers': providers, 'gateway': {'multiplex_profiles': False}, 'model': healthy,
              'auxiliary': {'title_generation': {'enabled': False}}, 'terminal': {'cwd': str(home), 'timeout': 1200},
              'approvals': {'mode': 'off'}, 'platform_toolsets': {'cli': ['terminal']}}

    def write_config(model, known=True):
        (home / 'config.yaml').write_text(json.dumps({**config, 'model': model,
                                                      'providers': providers if known else {}}))

    write_config(healthy)
    env = child_env()
    env.update(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(root),
               OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=url, PYTHONUNBUFFERED='1',
               HERMES_GATEWAY_EXTERNAL_SUPERVISOR='1')
    sessions = {}

    def admissions():
        with closing(sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True)) as db:
            db.row_factory = sqlite3.Row
            return {r['request_id']: dict(r) for r in db.execute(
                'SELECT admission_id,request_id,target_session_id,status,outcome,seq FROM session_admissions')}

    def state(request_id):
        row = admissions().get(request_id) or {}
        return row.get('status'), row.get('outcome')

    def started():
        return ran.read_text().count('started') if ran.exists() else 0

    async def call(ws, method, **params):
        reply = await rpc(ws, method, **params)
        assert 'result' in reply, reply
        return reply['result']

    async def until(predicate, what, timeout=60):
        await async_wait_until(predicate, timeout=timeout, interval=.05, what=what)

    async def create(ws, name):
        sessions[name] = (await call(ws, 'session.create', source='cli', request_id='journey-' + name, cwd=str(home),
                                     toolsets=['terminal']))['session_id']
        return sessions[name]

    def home_notices(snapshot):
        return [m for m in snapshot['messages'] if 'home_task' in (m.get('display_metadata') or {})]

    async def first(desc, owner):
        async with websocket(home, desc) as ws:
            idle = await create(ws, 'idle')
            await call(ws, 'prompt.submit', session_id=idle, input_id='IDLE', text='HELLO')
            await until(lambda: state('IDLE') == ('terminal', 'completed'), 'idle chat finishes')

            parent = (await call(ws, 'session.resume', home=True, session_id='', include_inventory=False))['session_id']
            sessions['home'] = parent
            await call(ws, 'prompt.submit', session_id=parent, input_id='DISPATCH', text='DISPATCH')
            await until(lambda: state('DISPATCH') == ('terminal', 'completed'), 'Home dispatches its task')
            await until(lambda: any('CHILD_SLOW' in text for text in peer.streaming), 'child task streams')

            stream = await create(ws, 'stream')
            await call(ws, 'prompt.submit', session_id=stream, input_id='STREAM', text='SLOW')
            await until(lambda: peer.streaming.count('SLOW') == 1, 'stream chat streams')
            await call(ws, 'prompt.submit', session_id=stream, input_id='STREAM_FOLLOWER', text='STREAM_FOLLOWER', queued=True)

            tool = await create(ws, 'tool')
            await call(ws, 'prompt.submit', session_id=tool, input_id='TOOL', text='RUN_TOOL')
            await until(lambda: started() == 1, 'tool chat command starts')
            await call(ws, 'prompt.submit', session_id=tool, input_id='TOOL_FOLLOWER', text='TOOL_FOLLOWER', queued=True)

            stopped = await create(ws, 'stopped')
            await call(ws, 'prompt.submit', session_id=stopped, input_id='STOP_ME', text='SLOW')
            await until(lambda: peer.streaming.count('SLOW') == 2, 'stopped chat streams')
            await call(ws, 'prompt.submit', session_id=stopped, input_id='STOPPED_FOLLOWER', text='STOPPED_FOLLOWER',
                       queued=True)
            snap = await call(ws, 'session.resume', session_id=stopped)
            await call(ws, 'session.interrupt', session_id=stopped, hold_queue=True,
                       execution_generation=snap['execution_generation'])
            os.kill(owner.pid, signal.SIGKILL)  # the hard kill: nothing settles
            await asyncio.to_thread(owner.wait, 30)
        return {k: (r['status'], r['outcome']) for k, r in admissions().items()}

    async def second(desc):
        async with websocket(home, desc) as ws:
            # The backend cannot run turns: the safe continuations wait instead of failing for good.
            await until(lambda: any(k.startswith('restart-resume:') for k in admissions()), 'continuations admitted')
            resumed = {name: 'restart-resume:' + admissions()[rid]['admission_id']
                       for name, rid in (('stream', 'STREAM'),)}
            await until(lambda: state(resumed['stream']) == ('terminal', 'failed'), 'continuation meets the broken backend')
            stream = await call(ws, 'session.resume', session_id=sessions['stream'])
            assert any('cannot run turns yet' in str(m.get('content')) for m in stream['messages']), stream['messages'][-4:]
            await asyncio.sleep(2)  # health: allow HX013 -- proves nothing runs while the backend is broken
            assert state('STREAM_FOLLOWER') == ('queued', None), 'a follower ran past a waiting continuation'
            # The provider resolves again (a fixed release, a fixed config): the waiting work runs.
            write_config(healthy)
            await until(lambda: state('STREAM_FOLLOWER') == ('terminal', 'completed'), 'stream chat drains', timeout=120)
            child = next(k for k in admissions() if k.startswith('home-task:'))
            prefix = 'restart-resume:' + admissions()[child]['admission_id']
            await until(lambda: any(state(k) == ('terminal', 'completed') for k in admissions() if k.startswith(prefix)),
                        'child task finishes', timeout=120)
            home_view = {}
            for _ in range(200):
                home_view = await call(ws, 'session.resume', session_id=sessions['home'], include_inventory=False)
                if any('Task completed' in str(m.get('content')) or 'Task needs attention' in str(m.get('content'))
                       for m in home_notices(home_view)):
                    break
                await asyncio.sleep(.25)
            stopped = await call(ws, 'session.resume', session_id=sessions['stopped'])
            tool = await call(ws, 'session.resume', session_id=sessions['tool'])
            return home_view, stopped, tool

    try:
        with daemon(root, home, env, barrier=False) as (owner, desc):
            before = asyncio.run(first(desc, owner))
        assert before['STREAM'] == ('started', None) and before['TOOL'] == ('started', None), before
        assert before['IDLE'] == ('terminal', 'completed'), before
        # The next release cannot resolve its provider (as on the day): it still boots.
        write_config(healthy, known=False)
        with daemon(root, home, env, barrier=False) as (_, desc):
            home_view, _stopped, tool = asyncio.run(second(desc))
        rows = admissions()
        settled = {k: (r['status'], r['outcome']) for k, r in rows.items()}
        # stream: interrupted, waited (one failed attempt on the broken backend), then finished.
        assert settled['STREAM'] == ('terminal', 'interrupted'), settled
        tries = sorted((k for k in rows if k.startswith('restart-resume:' + rows['STREAM']['admission_id'])),
                       key=lambda k: rows[k]['seq'])
        assert [settled[k] for k in tries] == [('terminal', 'failed'), ('terminal', 'completed')], settled
        assert rows[tries[-1]]['seq'] < rows['STREAM_FOLLOWER']['seq'] or settled['STREAM_FOLLOWER'] == (
            'terminal', 'completed'), settled
        order = [r['text'] for r in peer.requests if r['text'] == 'STREAM_FOLLOWER']
        assert order == ['STREAM_FOLLOWER'], order
        # tool: its command may have run, so it closes quoting the message, is never re-run, and the queue goes on.
        assert settled['TOOL'] == ('terminal', 'interrupted'), settled
        assert settled['TOOL_FOLLOWER'][0] == 'terminal', settled
        assert not any(k.startswith('restart-resume:' + rows['TOOL']['admission_id']) for k in rows), settled
        assert started() == 1 and 'finished' not in ran.read_text()
        assert any('"RUN_TOOL"' in str(m.get('content')) and 'not be run again' in str(m.get('content'))
                   for m in tool['messages']), tool
        # idle: nothing new ran.
        assert not any(k.startswith('restart-resume:' + rows['IDLE']['admission_id']) for k in rows)
        # stopped: no continuation, follower held and never asked.
        assert not any(k.startswith('restart-resume:' + rows['STOP_ME']['admission_id']) for k in rows), settled
        assert settled['STOPPED_FOLLOWER'] == ('queued', None), settled
        assert not any(r['text'] == 'STOPPED_FOLLOWER' for r in peer.requests)
        # child: Home reports the real outcome, never "could not be confirmed".
        notices = ' | '.join(str(m.get('content')) for m in home_notices(home_view))
        assert 'Task completed' in notices or 'Task needs attention' in notices, notices
        assert 'ACK_RESUMED' in notices, notices
        assert 'could not be confirmed' not in notices, notices
    finally:
        peer.release.set()
        peer.shutdown()
        peer.server_close()
        thread.join(timeout=5)
        subprocess.run(['pkill', '-f', marker], check=False)
