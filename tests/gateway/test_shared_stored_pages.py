"""Clients asking for the same session list at the same time share one build of it, and never get an older one."""
import asyncio
import threading
from types import SimpleNamespace

import pytest
import pytest_asyncio

from tests.fixtures.storage_seed import seed_messages, seed_session
from tests.waiting import async_wait_until

LIST = {'scope': 'stored', 'picker': True, 'limit': 50}


@pytest_asyncio.fixture
async def owner(tmp_path, monkeypatch):
    from gateway import run
    from gateway.config import GatewayConfig
    from gateway.session import SessionStore
    from gateway.session_authority import initialize_session_authority
    from gateway.session_controls import AuthorityConnection

    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    monkeypatch.setattr(run, '_load_gateway_config', lambda: {'platform_toolsets': {'cli': []}})
    store = SessionStore(tmp_path / 'sessions', GatewayConfig())
    db = store.persistence

    def chat(sid):
        seed_session(db, sid, 'gui', model='m', cwd=str(tmp_path))
        seed_messages(db, sid, {'role': 'user', 'content': sid + ' question'})

    chat('first')
    runner = SimpleNamespace(session_store=store, _session_db=db, adapters={}, _draining=False,
                             _cached_agent_for=lambda route: None, _adapter_for_source=lambda source: None)
    authority = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id='owner')

    def connect(user='native', **kw):
        return AuthorityConnection(authority, object(), {
            'provider': kw.pop('provider', 'local'), 'user_id': user, 'profile_id': str(tmp_path),
            'instance_id': 'owner'}, **kw)
    return SimpleNamespace(connect=connect, chat=chat)


@pytest.fixture
def gated(monkeypatch):
    """Every build of a stored page waits for ``release``; ``builds`` counts them."""
    from gateway import session_listing
    real, gate = session_listing.stored_picker_sessions, SimpleNamespace(
        builds=0, started=threading.Event(), release=threading.Event())

    def build(*args, **kwargs):
        page = real(*args, **kwargs)
        gate.builds += 1
        gate.started.set()
        assert gate.release.wait(10)
        return page
    monkeypatch.setattr(session_listing, 'stored_picker_sessions', build)
    return gate


async def _listed(connection, **params):
    reply = await connection.dispatch({'id': 1, 'method': 'session.list', 'params': {**LIST, **params}})
    assert 'result' in reply, reply
    return {row['id'] for row in reply['result']['sessions']}


@pytest.mark.asyncio
async def test_many_clients_share_builds_and_none_misses_a_chat_made_before_it_asked(owner, gated, monkeypatch):
    from gateway.shared_reads import SharedReads
    asked, read = [], SharedReads.read

    def counted(self, key, build):
        asked.append(key)
        return read(self, key, build)
    monkeypatch.setattr(SharedReads, 'read', counted)
    early = asyncio.create_task(_listed(owner.connect()))
    assert await asyncio.to_thread(gated.started.wait, 10)
    owner.chat('second')  # after the running build read the store, before the others ask
    others = [asyncio.create_task(_listed(owner.connect())) for _ in range(30)]
    await async_wait_until(lambda: len(asked) == 31, what="every client asked")
    await asyncio.sleep(0)
    gated.release.set()
    assert await early == {'first'}
    assert await asyncio.gather(*others) == [{'first', 'second'}] * 30
    assert gated.builds == 2


@pytest.mark.asyncio
async def test_a_caller_with_other_rights_gets_its_own_page(owner, gated):
    gated.release.set()
    native, remote = await asyncio.gather(
        _listed(owner.connect()), _listed(owner.connect('remote', provider='remote', operator=True)))
    assert (native, remote) == ({'first'}, set())
    assert gated.builds == 2


@pytest.mark.asyncio
async def test_a_leaving_caller_does_not_cancel_the_page_and_a_failure_is_not_kept():
    from gateway.shared_reads import SharedReads
    shared, gate, runs = SharedReads(), asyncio.Event(), []

    async def build():
        runs.append(1)
        await gate.wait()
        if len(runs) == 1:
            return 'page'
        raise ValueError('store')

    leaver, stayer = (asyncio.create_task(shared.read('k', build)) for _ in range(2))
    await asyncio.sleep(0)
    leaver.cancel()
    gate.set()
    assert await stayer == 'page'
    with pytest.raises(ValueError):
        await shared.read('k', build)
    assert len(runs) == 2 and not shared._running and not shared._queued
