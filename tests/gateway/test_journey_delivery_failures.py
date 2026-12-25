"""Journey: sends and steers across real failures (docs/delivery-contract.md).

A real daemon, real SQLite, real sockets and a loopback model. The client here does only what the
contract asks: one id per message, and the same request again until it is answered. After every
failure each text must reach the model once and stand in the transcript once.
"""
import asyncio
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import sqlite3
import threading
from types import SimpleNamespace

import pytest

from tests.gateway.fixtures.local_recovery_probe import child_env, daemon, rpc, websocket
from tests.waiting import async_wait_until

pytestmark = pytest.mark.platforms('linux')
NOTE = 'interrupted by a Hermes backend restart'


class Model(BaseHTTPRequestHandler):
    """A user text starting ``HOLD`` streams one chunk and waits; ``TOOL`` runs one ``read_file`` first,
    so a steer lands at a tool boundary; anything else answers at once."""

    def log_message(self, *args):
        pass

    def _event(self, delta, finish=None):
        frame = {'id': 'local', 'model': 'm', 'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}],
                 'usage': {'prompt_tokens': 1, 'completion_tokens': 1, 'total_tokens': 2}}
        self.wfile.write(('data: ' + json.dumps(frame) + '\n\n').encode())
        self.wfile.flush()

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = body.get('messages', [])
        users = [str(m.get('content', '')) for m in messages if m['role'] == 'user']
        text, tooled = users[-1] if users else '', any(m['role'] == 'tool' for m in messages)
        self.server.requests.append(users)
        try:
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            if text.startswith(('HOLD', 'TOOL')) and not self.server.release.is_set():
                self._event({'role': 'assistant', 'content': 'Working'})
                self.server.holding.append(text)
                self.server.release.wait(120)
            if text.startswith('TOOL') and not tooled:
                self._event({'tool_calls': [{'index': 0, 'id': 'call_1', 'type': 'function', 'function': {
                    'name': 'read_file', 'arguments': json.dumps({'path': self.server.readable})}}]}, 'tool_calls')
            else:
                if tooled and self.server.hold_after_tool:
                    self.server.holding.append('AFTER_TOOL')
                    self.server.hold_after_tool_release.wait(120)
                self._event({'role': 'assistant', 'content': 'ACK'}, 'stop')
            self.wfile.write(b'data: [DONE]\n\n')
        except (BrokenPipeError, ConnectionResetError):
            pass


@pytest.fixture
def world(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    (home / 'note.txt').write_text('synthetic\n')
    peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    peer.daemon_threads, peer.block_on_close = True, False
    peer.requests, peer.holding, peer.release = [], [], threading.Event()
    peer.hold_after_tool, peer.hold_after_tool_release = False, threading.Event()
    peer.readable = str(home / 'note.txt')
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    url = f'http://127.0.0.1:{peer.server_port}/v1'
    (home / 'config.yaml').write_text(json.dumps({
        'gateway': {'multiplex_profiles': False}, 'providers': {'journey': {'base_url': url, 'api_key': 'loopback-only'}},
        'model': {'provider': 'journey', 'default': 'm'}, 'auxiliary': {'title_generation': {'enabled': False}},
        'terminal': {'cwd': str(home)}, 'platform_toolsets': {'cli': ['file']}}))
    env = child_env() | dict(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(root),
                             OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=url, PYTHONUNBUFFERED='1',
                             HERMES_GATEWAY_EXTERNAL_SUPERVISOR='1')

    def rows(sql):
        with closing(sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True)) as db:
            db.row_factory = sqlite3.Row
            return [dict(row) for row in db.execute(sql)]

    yield SimpleNamespace(home=home, peer=peer, rows=rows, boot=lambda: daemon(root, home, env, barrier=False))
    peer.release.set()
    peer.hold_after_tool_release.set()
    peer.shutdown()
    peer.server_close()


async def call(ws, method, **params):
    reply = await rpc(ws, method, **params)
    assert 'result' in reply, reply
    return reply['result']


async def create(ws, world, name='chat'):
    return (await call(ws, 'session.create', source='gui', request_id=name, cwd=str(world.home), toolsets=['file']))['session_id']


async def until(predicate, what, timeout=90):
    await async_wait_until(predicate, timeout=timeout, interval=.05, what=what)


def ledger(world):
    return {r['request_id']: (r['status'], r['outcome'])
            for r in world.rows('SELECT request_id,status,outcome FROM session_admissions')}


async def drained(world):
    await until(lambda: all(status == 'terminal' for status, _ in ledger(world).values()), 'every admission settles')


def read_once(world, *texts):
    """Each text stands in one stored user row, and no model request ever carried it twice."""
    stored = [str(r['content']) for r in world.rows("SELECT content FROM messages WHERE role='user' AND active=1")]
    for text in texts:
        assert sum(text in row for row in stored if NOTE not in row) == 1, (text, stored)
        carried = [sum(text in user for user in users if NOTE not in user) for users in world.peer.requests]
        assert max(carried) == 1, (text, carried)


async def steer(ws, sid, text, input_id):
    """A steer as a client sends it: the generation it last saw, which a restart makes stale."""
    seen = await call(ws, 'session.resume', session_id=sid)
    return await call(ws, 'session.steer', session_id=sid, execution_generation=seen['execution_generation'],
                      text=text, submission_id=input_id)


async def fire_and_drop(world, desc, method, **params):
    """Send one request and lose the network before its reply."""
    ws = await websocket(world.home, desc)
    await ws.send(json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params}))
    ws.transport.abort()


def test_a_dropped_network_never_loses_or_doubles_a_send_or_a_steer(world):
    async def go(desc):
        async with websocket(world.home, desc) as ws:
            sid = await create(ws, world)
            await call(ws, 'prompt.submit', session_id=sid, input_id='first', text='TOOL first')
            await until(lambda: world.peer.holding, 'the turn streams')
            generation = (await call(ws, 'session.resume', session_id=sid))['execution_generation']
        for attempt in range(3):
            await fire_and_drop(world, desc, 'session.steer', session_id=sid, execution_generation=generation,
                                text='STEER_A', submission_id='steer-a')
            await fire_and_drop(world, desc, 'prompt.submit', session_id=sid, input_id='send-b', text='SEND_B')
        async with websocket(world.home, desc) as ws:
            a = await steer(ws, sid, 'STEER_A', 'steer-a')
            b = await call(ws, 'prompt.submit', session_id=sid, input_id='send-b', text='SEND_B')
            assert a['admission_id'] != b['admission_id']
            world.peer.release.set()
            await drained(world)
    with world.boot() as (_, desc):
        asyncio.run(go(desc))
    assert set(ledger(world)) == {'first', 'steer-a', 'send-b'}
    read_once(world, 'STEER_A', 'SEND_B')


@pytest.mark.parametrize('read', [False, True], ids=['before the turn reads it', 'after the turn read it'])
def test_a_gateway_killed_mid_steer_delivers_it_once(world, read):
    world.peer.hold_after_tool = read
    seen = {}

    async def first(desc, owner):
        async with websocket(world.home, desc) as ws:
            seen['sid'] = sid = await create(ws, world)
            await call(ws, 'prompt.submit', session_id=sid, input_id='first', text='TOOL first')
            await until(lambda: world.peer.holding, 'the turn streams')
            seen['steer'] = await steer(ws, sid, 'STEER_K', 'steer-k')
            assert seen['steer']['disposition'] == 'steered'
            if read:
                world.peer.release.set()
                await until(lambda: any('STEER_K' in u for users in world.peer.requests for u in users), 'the model reads it')
            os.kill(owner.pid, signal.SIGKILL)
            await asyncio.to_thread(owner.wait, 30)

    async def second(desc):
        async with websocket(world.home, desc) as ws:
            again = await steer(ws, seen['sid'], 'STEER_K', 'steer-k')  # the client never got its receipt
            assert again['admission_id'] == seen['steer']['admission_id']
            await drained(world)

    with world.boot() as (owner, desc):
        asyncio.run(first(desc, owner))
    world.peer.release.set()
    world.peer.hold_after_tool_release.set()
    with world.boot() as (_, desc):
        asyncio.run(second(desc))
    read_once(world, 'STEER_K')


@pytest.mark.parametrize('wait', [0.0, 0.02, 0.1, 0.4])
def test_a_gateway_killed_mid_send_delivers_it_once(world, wait):
    seen = {}

    async def first(desc, owner):
        async with websocket(world.home, desc) as ws:
            seen['sid'] = await create(ws, world)
            await ws.send(json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'prompt.submit', 'params': {
                'session_id': seen['sid'], 'input_id': 'send', 'text': 'SEND_K'}}))
            await asyncio.sleep(wait)  # health: allow HX013 -- the kill lands at four points of the admission
            os.kill(owner.pid, signal.SIGKILL)
            await asyncio.to_thread(owner.wait, 30)

    async def second(desc):
        async with websocket(world.home, desc) as ws:
            await call(ws, 'prompt.submit', session_id=seen['sid'], input_id='send', text='SEND_K', outbox_replay=True)
            await drained(world)

    world.peer.release.set()
    with world.boot() as (owner, desc):
        asyncio.run(first(desc, owner))
    with world.boot() as (_, desc):
        asyncio.run(second(desc))
    read_once(world, 'SEND_K')


def test_a_frozen_gateway_answers_the_retries_with_one_message(world):
    async def go(desc, owner):
        async with websocket(world.home, desc) as ws:
            sid = await create(ws, world)
            await call(ws, 'prompt.submit', session_id=sid, input_id='first', text='TOOL first')
            await until(lambda: world.peer.holding, 'the turn streams')
            generation = (await call(ws, 'session.resume', session_id=sid))['execution_generation']
            os.kill(owner.pid, signal.SIGSTOP)
            try:
                for n in range(3):  # the client times out and asks again while nothing answers
                    for i, (method, params) in enumerate((
                            ('session.steer', dict(execution_generation=generation, text='STEER_F', submission_id='steer-f')),
                            ('prompt.submit', dict(input_id='send-f', text='SEND_F')))):
                        await ws.send(json.dumps({'jsonrpc': '2.0', 'id': 100 + n * 10 + i, 'method': method,
                                                  'params': {'session_id': sid, **params}}))
                    await asyncio.sleep(3)  # health: allow HX013 -- the freeze being tested
            finally:
                os.kill(owner.pid, signal.SIGCONT)
            answers = {}
            async with asyncio.timeout(60):
                while len(answers) < 6:
                    reply = json.loads(await ws.recv())
                    if isinstance(reply.get('id'), int) and reply['id'] >= 100:
                        assert 'result' in reply, reply
                        answers[reply['id']] = reply['result']['admission_id']
            assert len({v for k, v in answers.items() if k % 10 == 0}) == 1, answers
            assert len({v for k, v in answers.items() if k % 10 == 1}) == 1, answers
            world.peer.release.set()
            await drained(world)
    with world.boot() as (owner, desc):
        asyncio.run(go(desc, owner))
    read_once(world, 'STEER_F', 'SEND_F')


def test_many_active_threads_each_get_their_steer_and_send_once(world):
    count = 12
    names = [f'{n:02d}' for n in range(count)]

    async def thread(desc, name):
        async with websocket(world.home, desc) as ws:
            sid = await create(ws, world, 'chat-' + name)
            await call(ws, 'prompt.submit', session_id=sid, input_id='first-' + name, text='TOOL first ' + name)
            generation = (await call(ws, 'session.resume', session_id=sid))['execution_generation']
        await fire_and_drop(world, desc, 'session.steer', session_id=sid, execution_generation=generation,
                            text='STEER_' + name, submission_id='steer-' + name)
        await fire_and_drop(world, desc, 'prompt.submit', session_id=sid, input_id='send-' + name, text='SEND_' + name)
        async with websocket(world.home, desc) as ws:
            await steer(ws, sid, 'STEER_' + name, 'steer-' + name)
            await call(ws, 'prompt.submit', session_id=sid, input_id='send-' + name, text='SEND_' + name)

    async def go(desc):
        await asyncio.gather(*(thread(desc, name) for name in names))
        world.peer.release.set()
        await drained(world)
    with world.boot() as (_, desc):
        asyncio.run(go(desc))
    assert len(ledger(world)) == 3 * count
    read_once(world, *('STEER_' + n for n in names), *('SEND_' + n for n in names))
