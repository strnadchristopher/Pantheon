"""Agent messages, stops and asks across a crash or a restart at each durable boundary, and what closes an ask."""
import time

import pytest

from gateway import agent_outbox as outbox, agent_stops as stops, ask_flow, asks, session_agent_message as messages
from tests.gateway.test_agent_message import (admissions, agent_thread, circle, finish, message, stored_turn, tool,
                                              use_owner)
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway, resolve
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.gateway.test_unviewed_completion_notes import _restart
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


class Crash(Exception):
    """The gateway died here."""


def crash(*args, **kwargs):
    raise Crash


async def no_wake(*args, **kwargs):
    return None


def own(env, monkeypatch):
    use_owner(env, monkeypatch)
    monkeypatch.setattr('gateway.owner_identity.host_owner_subject', lambda: env.owner.subject)


async def restarted(env, tmp_path, monkeypatch, heard):
    """A new gateway over the same state.db, whose turns are only recorded."""
    runner, authority = await _restart(tmp_path, monkeypatch, env.authority)

    async def model(event):
        heard.append((event.source.chat_id, event.text))
        return finish()

    runner._handle_message = model
    return authority


def stopped_pair(env):
    """A stop between two threads that holds one message, as ``_stop`` leaves it."""
    (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
    stop = stops.create(env.store, pair=sorted((first, second)), between=[ada, bo], projects=[env.pid],
                        level='manager', why='a loop')
    outbox.add(env.store, {
        'id': 'agent-message:held', 'described': 'the agent of another thread in this project', 'text': 'Held words',
        'sender': {'agent_name': ada, 'session_id': first, 'role': 'thread', 'hops': 5, 'kind': 'question'},
        'to': {'name': bo, 'role': 'thread', 'session_id': second, 'project_id': env.pid, 'project': 'Sample project'},
        'at': time.time(), 'due': 0, 'why': 'a loop', 'kind': 'question', 'stop': stop['id']})
    return first, second, stop


@pytest.mark.asyncio
async def test_an_fyi_the_recipient_read_is_not_saved_again_when_the_senders_turn_is_replayed(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        notes, sent, gateway = [], [], [env.authority]
        monkeypatch.setattr('tools.project_tools.project_turn', lambda task_id: (gateway[0], task_id))

        async def model(event):
            if event.source.chat_id == first:
                sent.append(await message(first, bo, 'Noted', kind='fyi'))
            else:
                notes.append(await stored_turn(env, event))
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='a', text='Go')
        await async_wait_until(lambda: sent and not env.store.admissions.list(session_id=first), what='saved')
        cut, = admissions(env, first)
        await rpc(env.viewer, 'prompt.submit', session_id=second, input_id='b', text='Hi')
        await async_wait_until(lambda: notes and not env.store.admissions.list(session_id=second), what='read')
        await messages.flush(env.authority)
        assert 'Noted' in notes[0] and outbox.entries(env.store) == []

        gateway[0] = await restarted(env, tmp_path, monkeypatch, [])

        async def replayed(*args, **kwargs):  # the tool call of the admission that was cut, run again
            actor = messages.SessionActor(env.owner.subject, gateway[0].profile_id, messages.CAPABILITIES, 'agent_message')
            agents = messages.agents_of(gateway[0], actor)
            return cut, actor, agents, messages._sender(gateway[0], agents, first), lambda: None
        monkeypatch.setattr(messages, 'calling', replayed)
        try:
            again = await message(first, bo, 'Noted', kind='fyi')
            assert again['success'] and 'Already sent' in again['note'], again
            assert outbox.entries(gateway[0].persistence) == []
        finally:
            gateway[0]._agent_message_watch.cancel()


@pytest.mark.asyncio
@pytest.mark.parametrize('action', ['release', 'settle'])
@pytest.mark.parametrize('cut', ['after the record', 'before it is marked done'])
async def test_a_decision_cut_by_a_crash_is_finished_once_by_the_next_gateway(tmp_path, monkeypatch, action, cut):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        first, second, stop = stopped_pair(env)
        with monkeypatch.context() as patch:
            patch.setattr(*((messages, '_follow_stop', crash) if cut == 'after the record' else (stops, 'update', crash)))
            with pytest.raises(Crash):
                messages._close_stop(env.store, stop, action, 'Mia', 'Use port 9')
        heard = []
        authority = await restarted(env, tmp_path, monkeypatch, heard)
        store = authority.persistence
        try:
            for _ in range(2):
                await messages.flush(authority)
            if action == 'release':
                await async_wait_until(lambda: heard, what='the released message')
                assert [sid for sid, _ in heard] == [second] and outbox.entries(store) == []
            else:
                told, = outbox.entries(store)
                assert heard == [] and told['kind'] == 'fyi' and told['to']['session_id'] == first
                assert 'Mia settled it: Use port 9' in told['text']
                # Read, then followed once more: it is not told twice.
                outbox.remove(store, [told['id']])
                messages._follow_stop(store, stops.get(store, stop['id']))
                assert outbox.entries(store) == []
            assert stops.get(store, stop['id'])['followed']
        finally:
            authority._agent_message_watch.cancel()


@pytest.mark.asyncio
@pytest.mark.parametrize('recipient', ['free', 'draining', 'gone'])
async def test_a_release_says_where_the_message_is(tmp_path, monkeypatch, recipient):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        home, boss = (await _resume(env.viewer))['session_id'], (await resolve(env))['session_id']
        _, second, stop = stopped_pair(env)
        if recipient == 'gone':
            outbox.update(env.store, ['agent-message:held'], to={
                'name': 'Bo', 'role': 'thread', 'session_id': 'gone', 'project_id': env.pid, 'project': ''})
        said, heard, follow = [], [], messages._follow_stop

        def then_drain(*args):  # a restart begins once the release is recorded
            follow(*args)
            env.runner._draining = recipient == 'draining'
        monkeypatch.setattr(messages, '_follow_stop', then_drain)

        async def model(event):
            if event.source.chat_id == boss:
                said.append(await tool(boss, action='release', ask=stop['id']))
                env.runner._draining = False
            else:
                heard.append(event.source.chat_id)
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=boss, input_id='go', text='Let them')
        await async_wait_until(lambda: said, what='the release')
        assert said[0]['success'] and said[0]['state'] == 'released', said
        assert said[0]['delivery'] == {'free': 'queued', 'draining': 'waiting', 'gone': 'returned'}[recipient]
        assert stops.get(env.store, stop['id'])['state'] == 'released'
        await messages.flush(env.authority, now=time.time() + messages.RETRY_SECONDS + 1)
        await async_wait_until(lambda: heard, what='the words arrive')
        assert heard == [home if recipient == 'gone' else second]


@pytest.mark.asyncio
async def test_a_blocker_in_a_loop_wakes_the_manager_then_the_main_agent(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        home, boss = (await _resume(env.viewer))['session_id'], (await resolve(env))['session_id']
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        await circle(env, first, second, {first: bo, second: ada}, last='blocker')
        await async_wait_until(lambda: env.heard, what='the manager hears of the blocker')
        assert [sid for sid, _ in env.heard] == [boss] and 'Blocked work' in env.heard[0][1]
        await messages.flush(env.authority)
        for later in (7200, 90000):
            await messages.flush(env.authority, now=time.time() + later)
        await async_wait_until(lambda: len(env.heard) == 2, what='nobody acted')
        assert [sid for sid, _ in env.heard] == [boss, home]


def raise_ask(env, sid, level):
    return asks.create(env.store, session_id=sid, seq=0, project_id=env.pid, kind='question', text='Which port?',
                       why='Two fit.', level=level)['id']


@pytest.mark.asyncio
async def test_only_an_answer_closes_an_ask_a_manager_holds(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        await _resume(env.viewer)
        boss, (thread, ada) = (await resolve(env))['session_id'], agent_thread(env, 'voice')
        said, state = [], []

        async def model(event):
            if event.source.chat_id == boss:
                plain = event.text == 'Chat'
                for kind in ('result',) if plain else ('question', 'handoff', 'blocker', None, 'result'):
                    said.append(await message(boss, ada, f'Word {kind} {plain}', kind=kind))
                    state.append(asks.get(env.store, ask)['state'])
            return finish()

        env.runner._handle_message = model
        ask = raise_ask(env, thread, 'manager')
        await rpc(env.viewer, 'prompt.submit', session_id=boss, input_id='go', text='Chat')
        await async_wait_until(lambda: state and not env.store.admissions.list(session_id=boss), what='an unrelated turn')
        assert state == ['open'] and ask in said[0]['note'], 'a result from another turn answers nothing by itself'
        await ask_flow.drive(env.authority, no_wake)
        await async_wait_until(lambda: len(state) == 6, what='the turn the ask was handed over in')
        assert state[1:] == ['open'] * 4 + ['cleared'], said
        assert ask in said[4]['note']


@pytest.mark.asyncio
async def test_only_the_main_agent_naming_it_closes_an_ask_that_reached_the_person(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        home, boss = (await _resume(env.viewer))['session_id'], (await resolve(env))['session_id']
        thread, ada = agent_thread(env, 'voice')
        state = []

        async def model(event):
            sid = event.source.chat_id
            if sid in (home, boss):
                for name in (None, ask):
                    assert (await message(sid, ada, f'Port 9 {name}', kind='result', ask=name))['success']
                    state.append((sid, asks.get(env.store, ask)['state']))
            return finish()

        env.runner._handle_message = model
        ask = raise_ask(env, thread, 'person')
        for index, sid in enumerate((boss, home)):
            await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='go', text='Port 9, he says')
            await async_wait_until(lambda: len(state) == 2 * (index + 1), what='both sends')
        assert state == [(boss, 'open'), (boss, 'open'), (home, 'open'), (home, 'cleared')]


@pytest.mark.asyncio
@pytest.mark.parametrize('answers', [True, False])
async def test_the_brake_lets_only_an_answer_through(tmp_path, monkeypatch, answers):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        await _resume(env.viewer)
        boss, (thread, ada) = (await resolve(env))['session_id'], agent_thread(env, 'voice')
        monkeypatch.setattr(messages, 'MAX_HOPS', 0)
        ask, sent = raise_ask(env, thread, 'manager'), []

        async def model(event):
            if event.source.chat_id == boss:
                sent.append(await message(boss, ada, 'Port 9', kind='result', ask=ask if answers else None))
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=boss, input_id='go', text='Go')
        await async_wait_until(lambda: sent, what='the send')
        assert ('stopped' in sent[0]) is not answers, sent
        assert asks.get(env.store, ask)['state'] == ('cleared' if answers else 'open')


@pytest.mark.asyncio
async def test_an_answer_delivered_before_a_crash_closes_its_ask_after_it_and_arrives_once(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        own(env, monkeypatch)
        await _resume(env.viewer)
        boss, (thread, ada) = (await resolve(env))['session_id'], agent_thread(env, 'voice')
        ask, sent = raise_ask(env, thread, 'manager'), []

        async def model(event):
            if event.source.chat_id == boss:
                with monkeypatch.context() as patch:
                    patch.setattr(messages, '_close_asks', crash)
                    with pytest.raises(Crash):
                        await message(boss, ada, 'Port 9', kind='result', ask=ask)
                sent.append(True)
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=boss, input_id='go', text='Go')
        await async_wait_until(lambda: sent and not env.store.admissions.list(session_id=boss)
                               and not env.store.admissions.list(session_id=thread), what='the crash')
        assert asks.get(env.store, ask)['state'] == 'open' and len(admissions(env, thread)) == 1
        authority = await restarted(env, tmp_path, monkeypatch, [])
        try:
            await messages.flush(authority)
            assert asks.get(authority.persistence, ask)['state'] == 'cleared'
            assert outbox.entries(authority.persistence) == []
            assert len(authority.persistence.admissions.list(session_id=thread, pending_only=False)) == 1
        finally:
            authority._agent_message_watch.cancel()
