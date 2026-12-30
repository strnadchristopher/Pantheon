"""What a person said in Home stays readable across a restart and a new Home thread.

A real daemon, two processes over one isolated home, loopback model. A Home thread boundary changes
what the model receives. It never takes a message away from a client: the archived exchange is still
in the snapshot, and the prompt that opened the new thread is in it too, as a stored row or, until the
turn has stored it, in ``pending`` as ``started``. Clients paint both.
"""
import asyncio
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import threading

import pytest

from tests.gateway.fixtures.local_recovery_probe import Model, child_env, daemon, rpc, websocket

SAID = 'PLAN_THE_RESTART ' + 'detail ' * 3000


async def _until(ws, wanted, timeout=40):
    async with asyncio.timeout(timeout):
        while True:
            params = json.loads(await ws.recv()).get('params') or {}
            if wanted(params.get('type'), params.get('payload') or {}):
                return


async def _home(ws):
    return (await rpc(ws, 'session.resume', home=True, session_id='', include_inventory=False,
                      display_projection=True, display_only=True))['result']


async def _page(ws, sid):
    return (await rpc(ws, 'session.transcript', session_id=sid, order='latest', limit=100))['result']['rows']


def _stored(rows):
    return {(row.get('display_metadata') or {}).get('submission_id') for row in rows if row.get('role') == 'user'}


def _texts(rows):
    return [str(row.get('content') or row.get('text') or '') for row in rows]


@pytest.mark.platforms('linux')
def test_home_exchange_survives_restart_and_a_new_thread_for_every_reader(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    peer.requests = []
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    url = f'http://127.0.0.1:{peer.server_port}/v1'
    (home / 'config.yaml').write_text(json.dumps({
        'gateway': {'multiplex_profiles': False},
        'sessions': {'home_thread_idle_seconds': 1, 'home_thread_daily_hour': -1, 'coordinator_history_tokens': 0},
        'model': {'provider': 'custom', 'default': 'home-model', 'base_url': url},
        'auxiliary': {'title_generation': {'enabled': False}}, 'platform_toolsets': {'cli': []}}))
    env = child_env() | dict(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(root),
                             OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=url, PYTHONUNBUFFERED='1')

    async def before(desc):
        async with websocket(home, desc) as ws:
            sid = (await _home(ws))['session_id']
            assert 'result' in await rpc(ws, 'prompt.submit', session_id=sid, submission_id='said', text=SAID)
            await _until(ws, lambda kind, _: kind == 'message.complete')

    async def after(desc):
        async with websocket(home, desc) as ws, websocket(home, desc) as reader:
            sid = (await _home(ws))['session_id']
            await _home(reader)
            await asyncio.sleep(1.5)  # health: allow HX013 -- the idle gap that opens a new Home thread
            assert 'result' in await rpc(ws, 'prompt.submit', session_id=sid, submission_id='next', text='AND_THEN')
            await _until(reader, lambda kind, payload: kind == 'session.updated' and payload.get('transcript_changed'))
            during = await _home(reader)  # what a client does on that event
            during['page'] = await _page(reader, sid)
            await _until(ws, lambda kind, _: kind == 'message.complete')
            settled = await _home(reader)
            settled['page'] = await _page(reader, sid)
            return during, settled

    try:
        with daemon(root, home, env, barrier=False) as (_, desc):
            asyncio.run(before(desc))
        with daemon(root, home, env, barrier=False) as (_, desc):
            during, settled = asyncio.run(after(desc))
    finally:
        peer.shutdown()
        peer.server_close()

    waiting = {p['input_id'] for p in during['pending'] if p['status'] == 'started' and not p['automation']}
    for snapshot, pending in ((during, waiting), (settled, set())):
        for rows in (snapshot.get('display_messages') or snapshot['messages'], snapshot['page']):
            assert {'said', 'next'} <= _stored(rows) | pending
            assert 'said' in _stored(rows)
            assert any(text.startswith('RECOVERY_ACK_PLAN_THE_RESTART') for text in _texts(rows))
    # The model did get the short version: the boundary really opened a new thread.
    assert SAID not in json.dumps(peer.requests[-1])
