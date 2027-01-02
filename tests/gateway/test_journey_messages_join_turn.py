"""Journey: a person's messages reach Noah now, each exactly once and in order, text and pictures alike.

A real daemon on a disposable home, real SQLite, the real terminal tool and a loopback model that takes images.

* during a long command: the command moves to the background, the messages are read while it still runs, and its
  exit code and output arrive when it ends; an explicit Queue choice waits for its own turn.
* while the model is answering, and between turns: nothing is lost or repeated.
* the gateway is SIGKILLed inside a command: that turn closes quoting its message and is never run again, what was
  queued behind it runs, and new messages work.
* the gateway is SIGKILLed after a message moved the command to the background: the turn continues, and is told that
  the command's result is unknown.
"""
import asyncio
import base64
from contextlib import closing, suppress
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import sqlite3
import threading
import time

import pytest

from tests.gateway.fixtures.local_recovery_probe import child_env, daemon, rpc, websocket
from tests.waiting import async_wait_until

PNG = base64.b64decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==')


def _text(message):
    content = message.get('content') or ''
    return content if isinstance(content, str) else '\n'.join(part.get('text', '') for part in content)


def _pictures(message):
    content = message.get('content')
    return sum(part.get('type') == 'image_url' for part in content) if isinstance(content, list) else 0


class Model(BaseHTTPRequestHandler):
    """``RUN_<name>`` calls that terminal command once; ``THINK`` answers only when released."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = body.get('messages', [])
        last = messages[-1] if messages else {}
        text = _text(last) if last.get('role') == 'user' else ''
        self.server.requests.append({'at': time.monotonic(), 'messages': messages})
        message = {'role': 'assistant', 'content': 'ACK'}
        if 'THINK' in text:
            self.server.thinking.set()
            self.server.release.wait(60)
        for name, command in self.server.commands.items():
            if text.endswith(name) and 'backend restart' not in text:  # a continuation quotes the request
                message = {'role': 'assistant', 'content': None, 'tool_calls': [{
                    'index': 0, 'id': f'call_{len(self.server.requests)}', 'type': 'function',
                    'function': {'name': 'terminal', 'arguments': json.dumps({'command': command})}}]}
        frame = {'id': 'local', 'model': 'join-model', 'choices': [{
            'index': 0, 'delta': message, 'finish_reason': 'tool_calls' if 'tool_calls' in message else 'stop'}],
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


def _serve(tmp_path, commands):
    """The loopback model, its URL and the environment of a daemon on a disposable home that uses it."""
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    peer.daemon_threads, peer.block_on_close = True, False
    peer.requests, peer.thinking, peer.release, peer.commands = [], threading.Event(), threading.Event(), commands
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    url = f'http://127.0.0.1:{peer.server_port}/v1'
    (home / 'config.yaml').write_text(json.dumps({
        'gateway': {'multiplex_profiles': False},
        'model': {'provider': 'custom', 'default': 'join-model', 'base_url': url, 'supports_vision': True},
        'auxiliary': {'title_generation': {'enabled': False}}, 'terminal': {'cwd': str(home), 'timeout': 400},
        'approvals': {'mode': 'off'}, 'platform_toolsets': {'cli': ['terminal']}}))
    env = child_env()
    env.update(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(Path(__file__).resolve().parents[2]),
               OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=url, PYTHONUNBUFFERED='1',
               HERMES_GATEWAY_EXTERNAL_SUPERVISOR='1')
    return peer, url, env


@pytest.mark.platforms('linux')
def test_a_persons_messages_are_read_now_once_and_in_order(tmp_path):
    root, home, ran = Path(__file__).resolve().parents[2], tmp_path / 'state', tmp_path / 'ran.log'
    peer, url, env = _serve(tmp_path, {
        'RUN_BUILD': f"echo build >> {ran}; python3 -c 'import time; time.sleep(20)'; echo built >> {ran}; echo RESULT_77; exit 3",
        'RUN_DEPLOY': f"echo deploy >> {ran}; python3 -c 'import time; time.sleep(300)'"})

    def rows():
        with closing(sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True)) as db:
            return {r[0]: (r[1], r[2]) for r in db.execute('SELECT request_id,status,outcome FROM session_admissions')}

    def log():
        return ran.read_text().split() if ran.exists() else []

    def first_seen(name):
        """When the model first got the message, and the pictures that came with it."""
        for request in peer.requests:
            for message in request['messages']:
                if message['role'] == 'user' and name in _text(message):
                    return request['at'], _pictures(message)
        return None

    async def until(predicate, what, timeout=60):
        await async_wait_until(predicate, timeout=timeout, interval=.05, what=what)

    async def call(ws, method, **params):
        reply = await rpc(ws, method, **params)
        assert 'result' in reply, reply
        return reply['result']

    async def send(ws, sid, name, picture=False, **extra):
        if picture:
            path = home / 'cache' / 'images' / f'{name}.png'
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(PNG)
            extra['attachments'] = [{'path': str(path), 'mime': 'image/png'}]
        return await call(ws, 'prompt.submit', session_id=sid, submission_id=name, text=name, **extra)

    def settled(*names):
        return lambda: all(rows().get(name, ('',))[0] == 'terminal' for name in names)

    async def first(desc, owner):
        async with websocket(home, desc) as ws:
            sid = (await call(ws, 'session.create', source='gui', request_id='join', cwd=str(home), model='join-model',
                              provider='custom', base_url=url, toolsets=['terminal']))['session_id']
            # During a long command.
            await send(ws, sid, 'RUN_BUILD')
            await until(lambda: log() == ['build'], 'the command starts')
            await send(ws, sid, 'CMD_PIC', picture=True)
            await send(ws, sid, 'CMD_TEXT')  # this turn's too, or the next one's if it just ended
            await send(ws, sid, 'LATER', queued=True)
            await until(lambda: first_seen('CMD_PIC') and first_seen('CMD_TEXT'), 'the messages reach the model', timeout=15)
            assert log() == ['build'], 'the messages waited for the command'
            await until(settled('RUN_BUILD', 'CMD_TEXT', 'CMD_PIC', 'LATER'), 'the command turn settles')
            await until(lambda: first_seen_result(), 'the result is delivered')
            # While the model answers.
            await send(ws, sid, 'THINK')
            await until(peer.thinking.is_set, 'the model is answering')
            await send(ws, sid, 'MID_TEXT')
            await send(ws, sid, 'MID_PIC', picture=True)
            peer.release.set()
            await until(settled('THINK', 'MID_TEXT', 'MID_PIC'), 'the answer settles')
            # Between turns.
            await send(ws, sid, 'IDLE_TEXT')
            await until(settled('IDLE_TEXT'), 'text between turns')
            await send(ws, sid, 'IDLE_PIC', picture=True)
            await until(settled('IDLE_PIC'), 'picture between turns')
            # Killed inside a command, with a message queued behind it.
            await send(ws, sid, 'RUN_DEPLOY')
            await until(lambda: log()[-1] == 'deploy', 'the second command starts')
            await send(ws, sid, 'BEHIND', queued=True)
            os.kill(owner.pid, signal.SIGKILL)
            await asyncio.to_thread(owner.wait, 30)
        return sid

    def first_seen_result():
        return any(m['role'] == 'user' and 'RESULT_77' in _text(m) for r in peer.requests for m in r['messages'])

    async def second(desc, sid):
        async with websocket(home, desc) as ws:
            await until(settled('RUN_DEPLOY', 'BEHIND'), 'the queue continues')
            await send(ws, sid, 'NEW_TEXT')
            await send(ws, sid, 'NEW_PIC', picture=True)
            await until(settled('NEW_TEXT', 'NEW_PIC'), 'new messages settle')
            return await call(ws, 'session.resume', session_id=sid)

    try:
        with daemon(root, home, env, barrier=False) as (owner, desc):
            sid = asyncio.run(first(desc, owner))
        with daemon(root, home, env, barrier=False) as (_, desc):
            shown = asyncio.run(second(desc, sid))['messages']
    finally:
        peer.release.set()
        peer.shutdown()
        peer.server_close()

    final = rows()
    assert final['CMD_PIC'] == ('terminal', 'steered') and final['CMD_TEXT'][1] in ('steered', 'completed'), final
    assert final['LATER'] == ('terminal', 'completed') and final['RUN_DEPLOY'] == ('terminal', 'interrupted'), final
    assert all(first_seen(name)[1] == 1 for name in ('CMD_PIC', 'MID_PIC', 'IDLE_PIC', 'NEW_PIC'))
    for request in peer.requests:  # the model never gets a second copy, nor a picture message without its picture
        for name in ('CMD_PIC', 'MID_PIC', 'IDLE_PIC', 'NEW_PIC'):
            assert sum(name in _text(m) for m in request['messages'] if m['role'] == 'user') <= 1, name
    sent = ['CMD_PIC', 'CMD_TEXT', 'LATER', 'MID_TEXT', 'MID_PIC', 'IDLE_TEXT', 'IDLE_PIC', 'BEHIND', 'NEW_TEXT', 'NEW_PIC']
    said = '\n'.join(m.get('text') or str(m.get('content') or '') for m in shown if m['role'] == 'user')
    words = [word for word in said.split() if word in sent]
    assert words == sent, words
    assert log() == ['build', 'built', 'deploy'], 'a command was killed early or ran again'
    result = next(_text(m) for r in peer.requests for m in r['messages'] if m['role'] == 'user' and 'RESULT_77' in _text(m))
    assert 'exit code 3' in result.lower() or 'exit_code=3' in result or 'code 3' in result, result
    notices = [str(m.get('text') or m.get('content')) for m in shown if m.get('display_kind') == 'failed_turn']
    assert len(notices) == 1 and '"RUN_DEPLOY"' in notices[0] and 'not be run again' in notices[0], notices


@pytest.mark.platforms('linux')
@pytest.mark.live_system_guard_bypass  # the command outlives its gateway, so it is no child of this test when it is ended
def test_a_turn_resumed_after_a_kill_is_not_left_waiting_for_a_backgrounded_command(tmp_path):
    """A message moved the command to the background, then the gateway was SIGKILLed: the turn continues, the command is
    not started again, and the model is told that its result is unknown."""
    root, home, ran = Path(__file__).resolve().parents[2], tmp_path / 'state', tmp_path / 'ran.log'
    peer, url, env = _serve(tmp_path, {
        'RUN_DEPLOY': f"echo $$ >> {ran}; python3 -c 'import time; time.sleep(300)'"})

    async def call(ws, method, **params):
        reply = await rpc(ws, method, **params)
        assert 'result' in reply, reply
        return reply['result']

    async def first(desc, owner):
        async with websocket(home, desc) as ws:
            sid = (await call(ws, 'session.create', source='gui', request_id='bg', cwd=str(home), model='join-model',
                              provider='custom', base_url=url, toolsets=['terminal']))['session_id']
            await call(ws, 'prompt.submit', session_id=sid, submission_id='RUN_DEPLOY', text='RUN_DEPLOY')
            await async_wait_until(ran.exists, timeout=60, interval=.05, what='the command starts')
            await call(ws, 'prompt.submit', session_id=sid, submission_id='THINK', text='THINK')
            await async_wait_until(peer.thinking.is_set, timeout=60, interval=.05, what='the message reaches the model')
            os.kill(owner.pid, signal.SIGKILL)
            await asyncio.to_thread(owner.wait, 30)

    def resumed():
        return next((r['messages'] for r in peer.requests if 'backend restart' in _text((r['messages'] or [{}])[-1])), None)

    async def second():
        await async_wait_until(resumed, timeout=60, interval=.05, what='the turn continues')

    try:
        with daemon(root, home, env, barrier=False) as (owner, desc):
            asyncio.run(first(desc, owner))
        os.killpg(int(ran.read_text().split()[0]), signal.SIGKILL)  # the command ends while no gateway runs
        peer.release.set()
        with daemon(root, home, env, barrier=False):
            asyncio.run(second())
    finally:
        peer.release.set()
        peer.shutdown()
        peer.server_close()
        for pid in ran.read_text().split() if ran.exists() else ():
            with suppress(ProcessLookupError):
                os.killpg(int(pid), signal.SIGKILL)

    messages = resumed()
    assert any('yielded_to_background' in _text(m) for m in messages if m['role'] == 'tool'), messages
    assert 'its result is unknown' in _text(messages[-1]), messages[-1]
    assert len(ran.read_text().split()) == 1, 'the command ran again'
