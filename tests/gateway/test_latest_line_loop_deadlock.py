"""A worker publishing a row's latest line never waits on the owner loop under the session stream lock.

The worker held ``SessionEvents.lock`` while ``WSTransport.write`` waited for the loop to send, and the
loop, serving ``session.active_list``, was waiting for that same lock. The liveness watchdog then
restarted the gateway and stopped every running turn.
"""
import asyncio
import json
import threading
import time

import pytest

from gateway.session_contract import SessionRef
from gateway.session_controls import AuthorityConnection
from gateway.session_live_listing import live_entries, masked_pending, shown_before_read
from tests.gateway.test_authority_active_list import owner
from tests.waiting import async_wait_until
from tui_gateway import ws as ws_module


class Socket:
    def __init__(self):
        self.lines = []

    async def send_text(self, text):
        self.lines.append(json.loads(text)['params'])


def tool_start(authority, live, generation):
    assert authority.publish_execution('chat', generation, 'tool.start', {
        'tool_id': 't1', 'name': 'terminal', 'args': {'command': 'pytest -q'}}) is not None


def completion(authority, live, generation):
    from gateway.session_settlement_recovery import _publish_completion
    with live.event_stream.lock:
        _publish_completion(authority, live, SessionRef('live', 'chat'), {'admission_id': 'a1', 'request_id': 'r1'},
                            {'outcome': 'completed'}, 'All done', {'result': {}})


@pytest.mark.asyncio
@pytest.mark.parametrize(('publish', 'kind'), [(tool_start, 'action'), (completion, 'assistant')])
async def test_the_active_list_is_served_while_a_worker_publishes(owner, monkeypatch, publish, kind):  # health: allow F811 -- pytest fixture
    monkeypatch.setattr(ws_module, '_WS_WRITE_TIMEOUT_S', 3.0)
    await owner.submit('hi')
    authority, live, socket = owner.authority, owner.authority.sessions['chat'], Socket()
    sockets = [socket, Socket(), Socket()]
    for index, client in enumerate(sockets):
        authority.events[f'viewer-{index}'] = ws_module.WSTransport(client, asyncio.get_running_loop())
    worker = threading.Thread(target=publish, args=(authority, live, authority.executing['chat']), daemon=True)
    worker.start()
    # The loop is busy (no await here), so nothing it was asked to send can go out yet; then it takes the
    # stream lock, as the active list does for every session.
    worker.join(1.0)
    before = time.monotonic()
    masked_pending(live, [], shown_before_read(live))
    waited = time.monotonic() - before
    await asyncio.to_thread(worker.join, 5)
    assert waited < 1.0, f'the loop waited {waited:.1f}s for a lock whose holder was waiting for the loop'

    connection = AuthorityConnection(authority, object(), {'user_id': 'viewer'})
    assert [entry.session_id for entry in await live_entries(authority, connection.actor)] == ['chat']

    def latest(client):
        return [params['payload']['latest_kind'] for params in client.lines if params['type'] == 'session.latest']

    await async_wait_until(lambda: all(latest(client) for client in sockets), timeout=5)
    assert [latest(client) for client in sockets] == [[kind]] * 3


@pytest.mark.asyncio
async def test_posted_frames_keep_their_place_among_written_ones():
    socket = Socket()
    transport = ws_module.WSTransport(socket, asyncio.get_running_loop())

    def frame(kind):
        return {'jsonrpc': '2.0', 'method': 'event', 'params': {'type': kind}}

    def produce():
        transport.write(frame('message.delta'))
        transport.post(frame('session.latest'))
        transport.write(frame('message.complete'))

    await asyncio.to_thread(produce)
    assert [params['type'] for params in socket.lines] == ['message.delta', 'session.latest', 'message.complete']


@pytest.mark.asyncio
async def test_a_blocking_write_under_a_memory_lock_is_reported(monkeypatch):
    from gateway.session_events import SessionEvents
    from persistence.core import io_guard
    socket, events = Socket(), SessionEvents()
    transport = ws_module.WSTransport(socket, asyncio.get_running_loop())
    frame = {'jsonrpc': '2.0', 'method': 'event', 'params': {'type': 'session.latest'}}

    def write_locked():
        with events.lock:
            return transport.write(frame)

    monkeypatch.setattr(io_guard, '_mode', 'raise')
    with pytest.raises(io_guard.LoopWaitUnderMemoryLock, match='session_events .*write_locked'):
        await asyncio.to_thread(write_locked)
    # In production the frame still goes out; the holder just does not wait for it.
    monkeypatch.setattr(io_guard, '_mode', 'warn')
    worker = threading.Thread(target=write_locked, daemon=True)
    worker.start()
    worker.join(2)  # the loop is busy meanwhile
    assert not worker.is_alive()
    await async_wait_until(lambda: socket.lines, timeout=5)
    assert len(socket.lines) == 1
