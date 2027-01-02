"""Journey: ``/restart --force`` with several live chats, then a real second process picks them back up.

One ordinary daemon (real authority, SQLite, in-process agent loop with the real terminal tool, loopback
model), run as a supervised gateway so the forced restart exits for its supervisor; the test is that
supervisor and starts the second process on the same home.

* ``tool``: a person's turn is mid-``terminal`` (a long command) with two messages queued behind it. The
  force restart kills the command; the second process continues the turn first (hidden, from its
  transcript, the killed command recorded as interrupted) and the queued messages then run in order,
  each exactly once. The command is never re-run by the system.
* ``stopped``: a person pressed Stop (queue held) with one message queued; after the restart nothing in
  that chat runs (no continuation, the follower stays held) until the person releases it.
* ``failed``: a turn that failed before the restart stays failed and is not retried.
* a second force restart while the continuation itself is mid-tool resumes once more; a third does not
  (crash-loop cap), and the queued message still runs.
"""
import asyncio
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import sqlite3
import threading
import time

import pytest

from tests.gateway.fixtures.local_recovery_probe import child_env, daemon, rpc, websocket
from tests.waiting import async_wait_until

NOTE = 'interrupted by a Hermes backend restart'


class Model(BaseHTTPRequestHandler):
    """``RUN_TOOL`` (and a restart continuation of it) calls the long command once per request; ``FAIL``
    answers 400; every other user turn is answered directly."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = body.get('messages', [])
        last = messages[-1] if messages else {}
        text = str(next((m.get('content', '') for m in reversed(messages) if m['role'] == 'user'), ''))
        self.server.requests.append({'text': text, 'after_tool': last.get('role') == 'tool',
                                     'users': [str(m.get('content')) for m in messages if m['role'] == 'user'],
                                     'tools': [str(m.get('content')) for m in messages if m['role'] == 'tool']})
        if text == 'FAIL':
            payload = b'{"error": {"message": "bad request", "type": "invalid_request_error"}}'
            self.send_response(400)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
            return
        message = {'role': 'assistant', 'content': 'ACK_' + text.rsplit('\n', 1)[-1]}
        if last.get('role') == 'user' and text.endswith('RUN_TOOL') and self.server.tool_turns:
            self.server.tool_turns -= 1
            message = {'role': 'assistant', 'content': None, 'tool_calls': [{
                'index': 0, 'id': f'call_{len(self.server.requests)}', 'type': 'function',
                'function': {'name': 'terminal', 'arguments': json.dumps({'command': self.server.command})}}]}
        finish = 'tool_calls' if 'tool_calls' in message else 'stop'
        frame = {'id': 'local', 'model': 'resume-model', 'choices': [{'index': 0, 'delta': message, 'finish_reason': finish}],
                 'usage': {'prompt_tokens': 1, 'completion_tokens': 1, 'total_tokens': 2}}
        if body.get('stream'):
            payload, kind = ('data: ' + json.dumps(frame) + '\n\ndata: [DONE]\n\n').encode(), 'text/event-stream'
        else:
            frame['choices'][0]['message'] = frame['choices'][0].pop('delta')
            payload, kind = json.dumps(frame).encode(), 'application/json'
        try:
            self.send_response(200)
            self.send_header('Content-Type', kind)
            self.send_header('Content-Length', str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass


@pytest.mark.platforms('linux')
def test_force_restart_resumes_interrupted_chats_from_their_transcript(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    ran = home / 'ran.log'
    peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    peer.requests, peer.tool_turns = [], 3
    # Not ``sleep``: the terminal tool refuses a long foreground one.
    peer.command = f"echo started >> {ran}; python3 -c 'import time; time.sleep(120)'; echo finished >> {ran}"
    thread = threading.Thread(target=peer.serve_forever, daemon=True)
    thread.start()
    url = f'http://127.0.0.1:{peer.server_port}/v1'
    (home / 'config.yaml').write_text(json.dumps({
        'gateway': {'multiplex_profiles': False},
        'model': {'provider': 'custom', 'default': 'resume-model', 'base_url': url},
        'auxiliary': {'title_generation': {'enabled': False}}, 'terminal': {'cwd': str(home), 'timeout': 300},
        'approvals': {'mode': 'off'}, 'platform_toolsets': {'cli': ['terminal']}}))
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

    def started():
        return ran.read_text().count('started') if ran.exists() else 0

    def asked(text):
        return [r for r in peer.requests if r['text'] == text and not r['after_tool']]

    async def call(ws, method, **params):
        reply = await rpc(ws, method, **params)
        assert 'result' in reply, reply
        return reply['result']

    async def until(predicate, what, timeout=60):
        await async_wait_until(predicate, timeout=timeout, interval=.05, what=what)

    async def create(ws, name):
        sessions[name] = (await call(ws, 'session.create', source='cli', request_id='journey-' + name, cwd=str(home),
                                     model='resume-model', provider='custom', base_url=url,
                                     toolsets=['terminal']))['session_id']
        return sessions[name]

    async def force_restart(ws, owner, sid):
        reply = await call(ws, 'command.dispatch', name='restart', arg='--force', session_id=sid)
        await asyncio.to_thread(owner.wait, 90)
        return reply, owner.returncode

    async def first(desc, owner):
        async with websocket(home, desc) as ws:
            failed = await create(ws, 'failed')
            await call(ws, 'prompt.submit', session_id=failed, input_id='FAIL', text='FAIL')
            await until(lambda: admissions().get('FAIL', {}).get('status') == 'terminal', 'FAIL settles')

            stopped = await create(ws, 'stopped')
            await call(ws, 'prompt.submit', session_id=stopped, input_id='STOP_ME', text='RUN_TOOL')
            await until(lambda: started() == 1, 'stopped chat tool starts')
            await call(ws, 'prompt.submit', session_id=stopped, input_id='STOPPED_FOLLOWER', text='STOPPED_FOLLOWER',
                       queued=True)
            snap = await call(ws, 'session.resume', session_id=stopped)
            await call(ws, 'session.interrupt', session_id=stopped, hold_queue=True,
                       execution_generation=snap['execution_generation'])
            await until(lambda: admissions()['STOP_ME']['status'] == 'terminal', 'Stop settles')

            tool = await create(ws, 'tool')
            await call(ws, 'prompt.submit', session_id=tool, input_id='TOOL_TURN', text='RUN_TOOL')
            await until(lambda: started() == 2, 'tool chat command starts')
            for name in ('TOOL_FOLLOWER_1', 'TOOL_FOLLOWER_2'):
                await call(ws, 'prompt.submit', session_id=tool, input_id=name, text=name, queued=True)
            reply, code = await force_restart(ws, owner, tool)
        rows = admissions()
        return reply, code, {k: (r['status'], r['outcome']) for k, r in rows.items()}

    async def second(desc, owner):
        async with websocket(home, desc) as ws:
            resumed = 'restart-resume:' + admissions()['TOOL_TURN']['admission_id']
            await until(lambda: resumed in admissions(), 'continuation admitted')
            # The continuation is mid-tool again: force restart once more (attempt 2 of 2).
            await until(lambda: started() == 3, 'continuation re-plans the command itself')
            reply, code = await force_restart(ws, owner, sessions['tool'])
            return resumed, reply, code

    async def third(desc, resumed):
        async with websocket(home, desc) as ws:
            again = 'restart-resume:' + admissions()[resumed]['admission_id']
            await until(lambda: again in admissions(), 'second continuation admitted')
            await until(lambda: all(admissions()[k]['status'] == 'terminal'
                                    for k in (again, 'TOOL_FOLLOWER_1', 'TOOL_FOLLOWER_2')), 'tool chat drains')
            stopped = await call(ws, 'session.resume', session_id=sessions['stopped'])
            failed = await call(ws, 'session.resume', session_id=sessions['failed'])
            tool = await call(ws, 'session.resume', session_id=sessions['tool'])
            held = [r['input_id'] for r in stopped['pending'] if r['status'] == 'queued']
            assert stopped.get('queue_held') is True and held == ['STOPPED_FOLLOWER'], stopped['pending']
            assert not asked('STOPPED_FOLLOWER'), 'a held queue ran after the restart'
            return again, stopped, failed, tool

    try:
        with daemon(root, home, env, barrier=False) as (owner, desc):
            reply, code, after_first = asyncio.run(first(desc, owner))
        assert code == 75, code
        assert 'interrupting 1 running turn' in json.dumps(reply), reply
        assert after_first['TOOL_TURN'] == ('terminal', 'interrupted'), after_first
        assert after_first['TOOL_FOLLOWER_1'] == ('queued', None), after_first
        assert after_first['FAIL'] == ('terminal', 'failed'), after_first
        with daemon(root, home, env, barrier=False) as (owner, desc):
            resumed, _reply2, code2 = asyncio.run(second(desc, owner))
        assert code2 == 75, code2
        with daemon(root, home, env, barrier=False) as (_, desc):
            again, _stopped, _failed, tool = asyncio.run(third(desc, resumed))
        rows = admissions()
        assert rows[resumed]['outcome'] == 'interrupted', rows
        # Attempt cap: the second continuation was interrupted too, never a third (no crash loop).
        assert not any(k.startswith('restart-resume:' + rows[again]['admission_id']) for k in rows), rows
        assert rows[again]['outcome'] == 'completed', rows
        # Each continuation ran with the transcript: the original ask, the killed command's result, the note.
        continuations = [r for r in peer.requests if NOTE in r['text'] and not r['after_tool']]
        assert len(continuations) == 2, [r['text'][:80] for r in peer.requests]
        assert continuations[0]['users'][0] == 'RUN_TOOL', continuations[0]['users']
        assert any('interrupt' in t.lower() for t in continuations[0]['tools']), continuations[0]['tools']
        # Queued messages ran after the continuation, in order, exactly once, and FIFO order held.
        order = [r['text'] for r in peer.requests if r['text'] in ('TOOL_FOLLOWER_1', 'TOOL_FOLLOWER_2')]
        assert order == ['TOOL_FOLLOWER_1', 'TOOL_FOLLOWER_2'], order
        assert rows[again]['seq'] < rows['TOOL_FOLLOWER_1']['seq'] < rows['TOOL_FOLLOWER_2']['seq'], rows
        assert all(rows[k]['outcome'] == 'completed' for k in ('TOOL_FOLLOWER_1', 'TOOL_FOLLOWER_2')), rows
        # The system never re-ran the command: 1 (stopped chat) + 1 (original) + 1 (first continuation's own
        # call; the model chose to re-run it). The final continuation answered without a tool.
        assert started() == 3 and 'finished' not in ran.read_text(), ran.read_text()
        # The person's Stop held: no continuation for it, its follower never reached the model.
        assert not any(k.startswith('restart-resume:' + rows['STOP_ME']['admission_id']) for k in rows)
        assert rows['STOPPED_FOLLOWER']['status'] == 'queued', rows
        # The failed turn stayed failed and was asked once.
        assert len(asked('FAIL')) == 1 and rows['FAIL']['outcome'] == 'failed', rows
        # Visible history: the continuation is hidden, the original ask appears once.
        assert any(NOTE in str(m.get('content')) and m.get('display_kind') == 'hidden' for m in tool['messages'])
        history = json.dumps([m for m in tool['messages'] if m.get('display_kind') != 'hidden'])
        assert NOTE not in history, history[-2000:]
        assert history.count('"RUN_TOOL"') <= 1, history[-2000:]
        print(json.dumps({'first': after_first, 'settled': {k: (r['status'], r['outcome']) for k, r in rows.items()},
                          'started': started(), 'requests': [r['text'][-40:] for r in peer.requests]}))
    finally:
        peer.shutdown()
        peer.server_close()
        thread.join(timeout=5)
