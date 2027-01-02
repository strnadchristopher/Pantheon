"""Journey: an agent runs ``pantheon gateway restart`` in its own chat, on a real supervised daemon.

The daemon exits for its supervisor (the test), the second process continues the asking turn once with the
result, the continuation's attempt to restart again is refused by the loop guard and the daemon keeps
running, and the message queued behind the turn then runs once.
"""
import asyncio
from contextlib import closing
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import threading

import pytest

from tests.gateway.fixtures.local_recovery_probe import child_env, daemon, rpc, websocket
from tests.gateway.test_journey_force_restart_resume import Model
from tests.waiting import async_wait_until

ASKED = 'The backend restart this turn asked for is finished'


@pytest.mark.platforms('linux')
def test_an_agent_restarts_its_gateway_and_reports_in_the_same_chat(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    peer.requests, peer.tool_turns, peer.command = [], 2, 'pantheon gateway restart'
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

    def admissions():
        with closing(sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True)) as db:
            db.row_factory = sqlite3.Row
            return {r['request_id']: dict(r) for r in db.execute(
                'SELECT admission_id,request_id,status,outcome FROM session_admissions')}

    async def call(ws, method, **params):
        reply = await rpc(ws, method, **params)
        assert 'result' in reply, reply
        return reply['result']

    async def first(desc, owner):
        async with websocket(home, desc) as ws:
            sid = (await call(ws, 'session.create', source='cli', request_id='journey', cwd=str(home),
                              model='resume-model', provider='custom', base_url=url,
                              toolsets=['terminal']))['session_id']
            await call(ws, 'prompt.submit', session_id=sid, input_id='ASK', text='RUN_TOOL')
            await call(ws, 'prompt.submit', session_id=sid, input_id='FOLLOWER', text='FOLLOWER', queued=True)
            await asyncio.to_thread(owner.wait, 90)
            return owner.returncode

    async def second(desc, owner):
        async with websocket(home, desc):
            await async_wait_until(lambda: admissions()['FOLLOWER']['status'] == 'terminal', timeout=60,
                                   interval=.05, what='the queued message runs')
            assert owner.poll() is None, 'the loop guard let the continuation restart the gateway again'

    try:
        with daemon(root, home, env, barrier=False) as (owner, desc):
            assert asyncio.run(first(desc, owner)) == 75
        assert admissions()['ASK']['outcome'] == 'interrupted', admissions()
        with daemon(root, home, env, barrier=False) as (owner, desc):
            asyncio.run(second(desc, owner))
        rows = admissions()
        assert rows['restart-resume:' + rows['ASK']['admission_id']]['outcome'] == 'completed', rows
        told = [r for r in peer.requests if ASKED in r['text'] and not r['after_tool']]
        assert len(told) == 1 and 'build' in told[0]['text'], [r['text'] for r in peer.requests]
        refused = [r for r in peer.requests if ASKED in r['text'] and r['after_tool']]
        assert len(refused) == 1 and 'restart loop' in refused[0]['tools'][-1], refused
        assert len([r for r in peer.requests if r['text'] == 'FOLLOWER']) == 1
        assert len(json.loads((home / 'agent-restarts.json').read_text())) == 1
    finally:
        peer.shutdown()
        peer.server_close()
        thread.join(timeout=5)
