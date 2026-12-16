"""user-echo-v1 on the canonical owner: a prompt sent by one client reaches every other client.

One ordinary daemon (real authority, SQLite, in-process agent loop, loopback model) and two sockets
attached to one session. Client A submits; client B, which sent nothing, must receive A's text (and
A's submission id) on ``message.start`` before the first ``message.delta`` of the reply. A queued
prompt is echoed when its own turn starts, after the turn ahead of it completes.
"""
import asyncio
import json
from http.server import ThreadingHTTPServer
from pathlib import Path
import threading

import pytest

from tests.gateway.fixtures.local_recovery_probe import Model, child_env, daemon, rpc, websocket


async def _turn_frames(ws, completes, timeout=30):
    """The session event frames B reads until ``completes`` turns completed."""
    frames, done = [], 0
    async with asyncio.timeout(timeout):
        while done < completes:
            frame = json.loads(await ws.recv())
            if frame.get('method') != 'event':
                continue
            params = frame['params']
            frames.append((params['type'], params.get('payload') or {}))
            done += params['type'] == 'message.complete'
    return frames


@pytest.mark.platforms('linux')
def test_second_viewer_sees_the_user_prompt_before_the_reply_and_a_queued_one_in_order(tmp_path):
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
    (home / 'config.yaml').write_text(json.dumps({
        'gateway': {'multiplex_profiles': False},
        'model': {'provider': 'custom', 'default': 'echo-model', 'base_url': url},
        'auxiliary': {'title_generation': {'enabled': False}}, 'platform_toolsets': {'cli': []}}))
    env = child_env() | dict(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(root),
                             OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=url, PYTHONUNBUFFERED='1')

    async def journey(desc):
        async with websocket(home, desc) as a, websocket(home, desc) as b:
            described = (await rpc(a, 'runtime.describe'))['result']
            assert 'user-echo-v1' in described['capabilities']
            created = await rpc(a, 'session.create', request_id='echo-session', source='gui', cwd=str(home),
                                model='echo-model', provider='custom', base_url=url, toolsets=[])
            sid = created['result']['session_id']
            assert 'result' in await rpc(b, 'session.resume', session_id=sid)

            receipt = await rpc(a, 'prompt.submit', session_id=sid, submission_id='from-a-1',
                                text='HELLO_FROM_A see @session:other-chat.')
            assert 'result' in receipt, receipt
            frames = await _turn_frames(b, 1)
            kinds = [kind for kind, _ in frames]
            start = kinds.index('message.start')
            assert 'message.delta' not in kinds[:start], kinds
            echo = frames[start][1]['user_message']
            assert echo == {'text': 'HELLO_FROM_A see @session:other-chat.', 'submission_id': 'from-a-1',
                            'message_uid': None, 'attachments': [], 'session_refs': ['@session:other-chat']}
            assert 'display_kind' not in frames[start][1]

            # A queued prompt: its echo arrives when ITS turn starts, after the head's completion.
            await rpc(a, 'prompt.submit', session_id=sid, submission_id='head', text='BLOCK_STARTED')
            assert await asyncio.to_thread(peer.blocked.wait, 20)
            await rpc(a, 'prompt.submit', session_id=sid, submission_id='tail', text='QUEUED_AFTER', queued=True)
            peer.release.set()
            frames = await _turn_frames(b, 2)
            order = [(kind, (payload.get('user_message') or {}).get('submission_id'))
                     for kind, payload in frames if kind in ('message.start', 'message.complete')]
            assert order == [('message.start', 'head'), ('message.complete', None),
                             ('message.start', 'tail'), ('message.complete', None)], order

    try:
        with daemon(root, home, env, barrier=False) as (_, desc):
            asyncio.run(journey(desc))
    finally:
        peer.release.set()
        peer.shutdown()
        peer.server_close()
        thread.join(timeout=5)
