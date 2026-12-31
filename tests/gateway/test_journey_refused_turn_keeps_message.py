"""Journey: a turn refused before any agent runs keeps the person's message in the chat.

One ordinary daemon (real authority, SQLite, loopback model). The chat answers once, then the next
gateway cannot resolve its provider, so the next turn fails before an agent exists and nothing but the gateway can
save its message. The person reopens the chat, on the same gateway and after a restart, and must still
see what they typed, once, followed by the failed-turn notice.
"""
import asyncio
from contextlib import closing
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import threading

import pytest

from tests.gateway.fixtures.local_recovery_probe import Model, child_env, daemon, rpc, websocket
from tests.waiting import async_wait_until

REFUSED = 'KEEP_THIS_MESSAGE'


@pytest.mark.platforms('linux')
def test_a_refused_turns_message_is_there_when_the_chat_is_reopened(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    peer.requests = []
    peer.blocked, peer.release = threading.Event(), threading.Event()
    thread = threading.Thread(target=peer.serve_forever, daemon=True)
    thread.start()
    url = f'http://127.0.0.1:{peer.server_port}/v1'
    config = {'gateway': {'multiplex_profiles': False},
              'model': {'provider': 'lab', 'default': 'lab-model'},
              'providers': {'lab': {'base_url': url, 'api_key': 'loopback-only', 'model': 'lab-model'}},
              'auxiliary': {'title_generation': {'enabled': False}}, 'platform_toolsets': {'cli': []}}
    (home / 'config.yaml').write_text(json.dumps(config))
    env = child_env() | dict(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(root),
                             PYTHONUNBUFFERED='1')

    def outcome(request_id):
        with closing(sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True)) as db:
            row = db.execute('SELECT status,outcome FROM session_admissions WHERE request_id=?', (request_id,)).fetchone()
        return row and row[1] if row and row[0] == 'terminal' else None

    async def call(ws, method, **params):
        reply = await rpc(ws, method, **params)
        assert 'result' in reply, reply
        return reply['result']

    async def reopened(desc, sid):
        async with websocket(home, desc) as ws:
            shown = (await call(ws, 'session.resume', session_id=sid))['messages']
        return [(m['role'], m.get('display_kind'), m.get('content') or m.get('text')) for m in shown]

    async def answer(desc):
        async with websocket(home, desc) as ws:
            sid = (await call(ws, 'session.create', request_id='chat', source='gui', cwd=str(home), toolsets=[]))['session_id']
            await call(ws, 'prompt.submit', session_id=sid, input_id='warm', text='WARM')
            await async_wait_until(lambda: outcome('warm'), timeout=30, what='warm turn')
        assert outcome('warm') == 'completed'
        return sid

    async def refuse(desc, sid):
        asked = len(peer.requests)
        async with websocket(home, desc) as ws:
            await call(ws, 'session.resume', session_id=sid)
            await call(ws, 'prompt.submit', session_id=sid, input_id='refused', text=REFUSED)
            await async_wait_until(lambda: outcome('refused'), timeout=30, what='refused turn')
        assert outcome('refused') == 'failed'
        assert len(peer.requests) == asked, 'the turn was meant to be refused before any model call'
        return await reopened(desc, sid)

    try:
        with daemon(root, home, env, barrier=False) as (_, desc):
            sid = asyncio.run(answer(desc))
        # The next gateway cannot resolve the chat's provider.
        (home / 'config.yaml').write_text(json.dumps({**config, 'providers': {}}))
        with daemon(root, home, env, barrier=False) as (_, desc):
            same_gateway = asyncio.run(refuse(desc, sid))
        with daemon(root, home, env, barrier=False) as (_, desc):
            after_restart = asyncio.run(reopened(desc, sid))
    finally:
        peer.shutdown()
        peer.server_close()
        thread.join(timeout=5)
    for shown in (same_gateway, after_restart):
        assert [text for role, _, text in shown if role == 'user'] == ['WARM', REFUSED], shown
        assert shown[-1][:2] == ('assistant', 'failed_turn'), shown
        assert 'lab' in shown[-1][2] and 'Send it again' not in shown[-1][2], shown[-1]
