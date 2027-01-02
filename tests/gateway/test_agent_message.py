"""Threads, Project Managers and the main agent messaging each other through the real tool, owner FIFO and isolated stores."""
import asyncio
import json
import time
from functools import partial
from types import SimpleNamespace

import pytest

from agent.delegation_context import delegated_child_context
from agent.subagents import registry as subagents
from agent.subagents.toolsets import _resolve_child_toolsets
from gateway import agent_outbox as outbox, project_board_sessions as sessions
from gateway import session_agent_message as messages, session_home_dispatch as dispatch
from agent.tool_dispatch_helpers import make_tool_result_message
from gateway.agent_identity import MESSAGING_NOTE, agent_name, assign_agent
from gateway.run import GatewayRunner, _INTERRUPT_REASON_GATEWAY_RESTART
from gateway.response_filters import display_kind_for_event, persisted_user_metadata_for_event
from gateway.session_authority import SessionAuthority
from gateway.session_cli_turn import cli_turn
from gateway.session_contract import SessionRef
from gateway.session_cron import _admit_local_delivery
from gateway.session_display import worker_display_kwargs
from gateway.session_local import create_local_session
from gateway.session_managed_worker import worker_turn_scope
from gateway.session_operator import is_viewer_input
from gateway.run_turn_progress import _tool_complete_payload
from gateway.session_results import execution_result
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_home_dispatch import _tool, rpc
from tests.gateway.test_project_manager import board_thread, project_gateway, resolve
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.gateway.test_unviewed_completion_notes import _restart
from tests.waiting import async_wait_until
from tools import project_tools
from tools.registry import registry
from tui_gateway.server import _history_to_messages
from tui_gateway.user_echo import admission_user_echo

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def agent_thread(env, cid):
    sid = board_thread(env, cid)
    assign_agent(env.authority, sid)
    return sid, agent_name(env.authority, sid)


def use_owner(env, monkeypatch):
    monkeypatch.setattr(messages, 'STARTING_WAIT', 0)  # these model stubs adopt no agent unless the test does
    monkeypatch.setattr(messages, 'host_owner_subject', lambda: env.owner.subject)
    monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
    # The tool finds its chat through the turn's workspace route, which these model stubs do not open.
    monkeypatch.setattr(project_tools, 'project_turn', lambda task_id: (env.authority, task_id))


async def message(sid, name, text, kind=None, ask=None):
    return json.loads(await asyncio.to_thread(
        project_tools._message_action, {'name': name, 'text': text, 'kind': kind, 'ask': ask}, sid))


def admissions(env, sid):
    return env.store.admissions.list(session_id=sid, pending_only=False)


@pytest.mark.asyncio
async def test_two_threads_exchange_messages_signed_by_the_gateway(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        seen, sent = [], []

        async def model(event):
            sid = event.source.chat_id
            turn = cli_turn(event.message_id)
            seen.append(SimpleNamespace(sid=sid, text=event.text, api=turn.get('api_text'),
                                        author=turn.get('turn_author'), kind=display_kind_for_event(event),
                                        metadata=persisted_user_metadata_for_event(event)))
            if sid == first and len(seen) == 1:
                sent.append(await message(sid, bo.lower(), 'Which port? @file:secret'))
                sent.append(await message(sid, bo, 'Which port? @file:secret'))
            elif sid == second:
                sent.append(await message(sid, f'@session:{first}', 'Port 9'))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Ask the other agent')
        await async_wait_until(lambda: len(seen) == 3, what='the question and its answer')
        await async_wait_until(lambda: not env.store.admissions.list(session_id=first), what='settled')
        assert [turn.sid for turn in seen] == [first, second, first]
        assert [(item['success'], item['to']) for item in sent] == [(True, bo), (True, bo), (True, ada)]
        assert len(admissions(env, second)) == 1, 'the same message twice in one turn is one delivery'

        asked, answered = seen[1], seen[2]
        assert (asked.kind, asked.metadata['agent_message']) == (
            'agent_message', {'agent_name': ada, 'session_id': first, 'role': 'thread', 'project': 'Sample project'})
        assert asked.text == f'From {ada}, another project agent:\n\nWhich port? @file:secret'
        assert 'not from the user' in asked.api and asked.api.endswith('Which port? @file:secret')
        assert asked.author['is_bot'] is True and asked.author['name'] == ada
        assert answered.metadata['agent_message']['session_id'] == second

        row = admissions(env, second)[0]
        payload = {'payload': dict(row.payload), 'request_id': row.request_id}
        assert not is_viewer_input(payload), 'another agent never holds the person\'s own-input permissions'
        assert sessions._machinery_payload(row.payload)
        assert admission_user_echo(payload)['agent_sender'] == {
            'agent_name': ada, 'session_id': first, 'role': 'thread', 'project': 'Sample project'}


def finish():
    execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
    return 'Done.'


async def tool(sid, **args):
    return json.loads(await asyncio.to_thread(project_tools.handle_project, args, task_id=sid))


async def stored_turn(env, event):
    """What the runner puts on this turn's user message, stored as the agent stores it."""
    sid = event.source.chat_id
    note = await asyncio.to_thread(messages.waiting_notes, env.authority, sid)
    seed_messages(env.store, sid, {'role': 'user', 'content': event.text, 'api_content': f'{event.text}\n\n{note}'})
    return note


@pytest.mark.asyncio
async def test_an_fyi_wakes_nobody_and_rides_the_next_turn_once_in_order(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        sent, notes, lose = [], [], [True]

        async def model(event):
            sid = event.source.chat_id
            if sid == first:
                for text, kind in (('One', 'fyi'), ('Two', 'fyi'), ('Which port?', None)):
                    if event.text == 'Ask' or kind:
                        sent.append(await message(sid, bo, f'{event.text} {text}', kind=kind))
                return finish()
            if lose:  # the turn dies before its message is stored
                lose.clear()
                notes.append(await asyncio.to_thread(messages.waiting_notes, env.authority, sid))
                raise RuntimeError('lost')
            notes.append(await stored_turn(env, event))
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='a', text='Tell')
        await async_wait_until(lambda: len(sent) == 2 and not env.store.admissions.list(session_id=first), what='both saved')
        await messages.flush(env.authority, now=time.time() + 90000)
        assert admissions(env, second) == [], 'an FYI never starts a turn, however long it waits'
        assert [(item['status'], item['kind']) for item in sent] == [('held', 'fyi')] * 2
        # Any turn carries them: here the person's own, which is lost, and then an automatic one.
        await rpc(env.viewer, 'prompt.submit', session_id=second, input_id='b', text='Hi')
        await async_wait_until(lambda: notes and not env.store.admissions.list(session_id=second), what='the lost turn')
        await messages.flush(env.authority)
        assert await _admit_local_delivery(env.authority, second, 'Check', {}, request_id='check', producer='process')
        await async_wait_until(lambda: len(notes) == 2 and not env.store.admissions.list(session_id=second), what='the next')
        assert notes[0] == notes[1] and notes[1].index('Tell One') < notes[1].index('Tell Two')
        assert ada in notes[1] and 'not from the user' in notes[1]
        # An unmarked message wakes a thread that is not finished, and nothing read is read again.
        with sessions.database(env.authority) as db, write_txn(db):
            project_board.update(db, project_board.get(db, env.pid, 'screen'), status='needs_you')
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='c', text='Ask')
        await async_wait_until(lambda: len(notes) == 3 and not env.store.admissions.list(session_id=second), what='woken')
        assert 'Tell' not in notes[2] and notes[2].count('Ask One') == notes[2].count('Ask Two') == 1
        await messages.flush(env.authority)
        assert outbox.entries(env.store) == []
        assert not (await message(first, bo, 'x', kind='gossip'))['success']


@pytest.mark.asyncio
async def test_a_turn_that_stored_its_fyis_and_then_failed_does_not_get_them_again(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        notes = []

        async def model(event):
            if event.source.chat_id == first:
                await message(first, bo, 'Noted', kind='fyi')
                return finish()
            notes.append(await stored_turn(env, event))
            if len(notes) == 1:  # the same turn asked again (a retry) replays the stored row instead
                assert await asyncio.to_thread(messages.waiting_notes, env.authority, second) == ''
                raise RuntimeError('failed after storing')
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='a', text='Go')
        await async_wait_until(lambda: outbox.entries(env.store), what='saved')
        for index in range(2):
            await rpc(env.viewer, 'prompt.submit', session_id=second, input_id=f'b{index}', text='Hi')
            await async_wait_until(lambda: len(notes) == index + 1 and not env.store.admissions.list(session_id=second), what='ran')
            await messages.flush(env.authority)
        assert 'Noted' in notes[0] and notes[1] == ''


async def circle(env, first, second, names, *, last='question'):
    """Two agents answer each other until something other than delivery happens; returns what each send said."""
    results = []

    async def model(event):
        sid = event.source.chat_id
        if sid in (first, second) and len(results) <= messages.MAX_HOPS:
            kind = last if len(results) == messages.MAX_HOPS else 'question'
            results.append(await message(sid, names[sid], f'Again {len(results)}', kind=kind))
        elif sid not in (first, second) or len(results) > messages.MAX_HOPS:
            env.heard.append((sid, event.text))
        return finish()

    env.heard = []
    env.runner._handle_message = model
    await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
    await async_wait_until(lambda: len(results) == messages.MAX_HOPS + 1, what='the stop')
    await async_wait_until(lambda: not any(env.store.admissions.list(session_id=sid) for sid in (first, second)), what='idle')
    return results


@pytest.mark.asyncio
@pytest.mark.parametrize('decision', ['release', 'settle', 'person'])
async def test_a_loop_stops_until_its_manager_decides_also_after_a_restart(tmp_path, monkeypatch, decision):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr('gateway.owner_identity.host_owner_subject', lambda: env.owner.subject)
        home, boss = (await _resume(env.viewer))['session_id'], (await resolve(env))['session_id']
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        gateway = [env.authority]
        monkeypatch.setattr(project_tools, 'project_turn', lambda task_id: (gateway[0], task_id))
        results = await circle(env, first, second, {first: bo, second: ada})
        stop = results[-1]['stopped']
        assert results[-1]['status'] == 'held' and 'without the user' in results[-1]['note']
        await messages.flush(env.authority)
        assert env.heard == admissions(env, boss) == admissions(env, home) == [], 'a loop alone starts no turn'
        notice, = [entry for entry in outbox.entries(env.store) if entry['kind'] == 'fyi']
        assert notice['to']['session_id'] == boss and stop in notice['text'] and 'Again 4' in notice['text']

        runner, gateway[0] = await _restart(tmp_path, monkeypatch, env.authority)
        said, heard = {}, []

        async def model(event):
            sid = event.source.chat_id
            if sid == first and event.text == 'Decide':
                said['party'] = await tool(sid, action='release', ask=stop)
            elif sid == first and event.text == 'Go on':
                said['again'] = await message(sid, bo, 'Fresh', kind='question')
            elif sid == boss:
                said['listed'] = await tool(sid, action='stopped')
                said['read'] = await tool(sid, action='stopped', ask=stop)
                said['done'] = await tool(sid, action=decision, ask=stop, text='Use port 9')
                said['after'] = await tool(sid, action='stopped', ask=stop)
            else:
                heard.append((sid, event.text))
            return finish()

        runner._handle_message = model
        viewer = type(env.viewer)(gateway[0], SimpleNamespace(write=lambda frame: True), {
            'provider': 'local', 'user_id': env.owner.subject, 'profile_id': gateway[0].profile_id,
            'instance_id': gateway[0].instance_id, 'capabilities': env.owner.capabilities, 'native_bootstrap': True})
        store = gateway[0].persistence
        try:
            await messages.flush(gateway[0], now=time.time() + 60)
            assert heard == [] and [entry['stop'] for entry in outbox.entries(store) if 'stop' in entry] == [stop]
            await rpc(viewer, 'prompt.submit', session_id=first, input_id='no', text='Decide')
            await async_wait_until(lambda: said, what='a party tried')
            assert not said['party']['success'], said
            if decision == 'person':
                await rpc(viewer, 'prompt.submit', session_id=first, input_id='more', text='Go on')
                await async_wait_until(lambda: 'again' in said, what='his prompt ran')
                assert said['again']['stopped'] == stop and heard == [], 'his prompt runs, and lifts no stop'
                assert [entry['text'] for entry in outbox.entries(store) if entry.get('stop')] == ['Again 4', 'Fresh']
                return
            await rpc(viewer, 'prompt.submit', session_id=boss, input_id='decide', text='Settle the loop')
            await async_wait_until(lambda: 'after' in said, what='the decision')
            assert [item['ask'] for item in said['listed']['stopped']] == [stop]
            assert [item['text'] for item in said['read']['messages']] == ['Again 4']
            assert said['done']['success'], said
            if decision == 'release':
                await async_wait_until(lambda: heard, what='the released message')
                assert len(heard) == 1 and heard[0][1].endswith('Again 4')
                assert outbox.entries(store) == [] and said['after']['state'] == 'released'
            else:
                assert said['after']['state'] == 'settled' and said['after']['messages'][0]['text'] == 'Again 4'
                await messages.flush(gateway[0])
                left, = outbox.entries(store)
                assert heard == [] and left['kind'] == 'fyi' and 'Use port 9' in left['text']
        finally:
            await viewer.close()
            gateway[0]._agent_message_watch.cancel()


@pytest.mark.asyncio
@pytest.mark.parametrize('pair', ['manager', 'main'])
@pytest.mark.parametrize('last', ['question', 'blocker'])
async def test_a_stop_above_the_managers_wakes_the_main_agent_only_for_blocked_work(tmp_path, monkeypatch, pair, last):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home, boss = (await _resume(env.viewer))['session_id'], (await resolve(env))['session_id']
        thread, ada = agent_thread(env, 'voice')
        other = boss if pair == 'manager' else home
        results = await circle(env, thread, other, {thread: other, other: ada}, last=last)
        stop = results[-1]['stopped']
        await messages.flush(env.authority)
        if last == 'blocker':
            await async_wait_until(lambda: env.heard, what='the main agent is woken')
            assert [sid for sid, _ in env.heard] == [home]
        else:
            assert env.heard == []
            notice, = [entry for entry in outbox.entries(env.store) if entry['kind'] == 'fyi']
            assert notice['to']['session_id'] == home and stop in notice['text']
        for later in (60, 7200, 90000):
            await messages.flush(env.authority, now=time.time() + later)
        await async_wait_until(lambda: not env.store.admissions.list(session_id=home), what='settled')
        assert len(env.heard) == (last == 'blocker'), 'one wake for blocked work, none for a loop'


@pytest.mark.asyncio
async def test_the_main_agent_cannot_release_its_own_loop_from_the_turn_the_other_started(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        thread, ada = agent_thread(env, 'voice')
        said = []

        async def model(event):
            sid = event.source.chat_id
            sent = await message(sid, home if sid == thread else ada, 'Again')
            if sid == home and 'stopped' in sent:
                said.append(await tool(home, action='release', ask=sent['stopped']))
            return finish()

        env.runner._handle_message = model
        monkeypatch.setattr(messages, 'MAX_HOPS', 1)
        await rpc(env.viewer, 'prompt.submit', session_id=thread, input_id='go', text='Start')
        await async_wait_until(lambda: said, what='the main agent tried')
        assert not said[0]['success'] and 'carry on the loop' in said[0]['error']


@pytest.mark.asyncio
async def test_messages_saved_by_the_version_before_are_delivered(tmp_path, monkeypatch):
    """No ``kind``, held past the old brake: it goes out at its time, once, without a stop."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        heard = []

        async def model(event):
            heard.append((event.source.chat_id, event.text))
            return finish()

        env.runner._handle_message = model
        outbox.add(env.store, {
            'id': 'agent-message:old', 'described': 'the agent of another thread in this project', 'text': 'Old words',
            'sender': {'agent_name': ada, 'session_id': first, 'role': 'thread', 'hops': 6},
            'to': {'name': bo, 'role': 'thread', 'session_id': second, 'project_id': env.pid, 'project': 'Sample project'},
            'at': time.time(), 'due': time.time() + 600, 'why': 'agents passed messages back and forth', 'told': True})
        await messages.flush(env.authority)
        assert heard == []
        await messages.flush(env.authority, now=time.time() + 601)
        await async_wait_until(lambda: heard, what='the old message')
        assert len(heard) == 1 and heard[0][0] == second and heard[0][1].endswith('Old words')
        assert outbox.entries(env.store) == []


@pytest.mark.asyncio
async def test_the_hourly_limit_delays_and_tells_nobody(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        monkeypatch.setattr(messages, 'HOURLY_LIMIT', 0)
        sent, heard = [], []

        async def model(event):
            if event.source.chat_id == first:
                sent.append(await message(first, bo, 'Hello'))
            else:
                heard.append(event.source.chat_id)
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: sent, what='the send')
        assert sent[0]['status'] == 'held' and 'in an hour' in sent[0]['note']
        await messages.flush(env.authority)
        assert heard == [] and admissions(env, home) == [], 'the notice is only logged'
        await messages.flush(env.authority, now=time.time() + 3601)
        await async_wait_until(lambda: heard == [second], what='delivered later')


@pytest.mark.asyncio
@pytest.mark.parametrize('sender', ['thread', 'manager', 'main', 'assignment'])
async def test_a_turn_the_gateway_started_can_message(tmp_path, monkeypatch, sender):
    """A background completion or automatic check runs under ``automation:<route>``, not the person."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        thread, _ = agent_thread(env, 'voice')
        target, bo = agent_thread(env, 'screen')
        if sender == 'assignment':
            sid = (await sessions.create_task_chat(env.authority, env.owner, 'loose', None)).session_id
            env.store.state_meta.set(dispatch._ACTIVE, json.dumps({sid: {
                'principal': env.owner.subject, 'request_id': 'loose', 'title': 'Loose', 'phase': 'new'}}))
        else:
            sid = {'thread': thread, 'main': home}.get(sender) or (await resolve(env))['session_id']
        sent, heard = [], []

        async def model(event):
            if event.source.chat_id == sid and event.text == 'Check on it':
                sent.append(await message(sid, bo, 'The build ended'))
            elif event.source.chat_id == target:
                heard.append(event.text)
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='go', text='Start')
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='the first turn')
        assert await _admit_local_delivery(env.authority, sid, 'Check on it', {}, request_id='check', producer='process')
        await async_wait_until(lambda: sent, what='the automatic turn')
        assert admissions(env, sid)[-1].principal_id.startswith('automation:')
        assert sent[0]['success'], sent
        await async_wait_until(lambda: heard, what='the message')


@pytest.mark.asyncio
async def test_a_message_sent_while_the_gateway_restarts_is_kept(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        sent, heard = [], []

        async def model(event):
            if event.source.chat_id == first:
                env.runner._draining = True
                sent.append(await message(first, bo, 'Before the restart'))
                env.runner._draining = False
            else:
                heard.append(event.text)
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: sent, what='the send')
        assert sent[0]['success'] and sent[0]['status'] == 'held', sent
        assert admissions(env, second) == [] and len(outbox.entries(env.store)) == 1
        for _ in range(2):  # the second pass finds nothing left to send
            await messages.flush(env.authority, now=time.time() + messages.RETRY_SECONDS + 1)
        await async_wait_until(lambda: heard, what='the saved message')
        assert len(admissions(env, second)) == 1 and heard[0].endswith('Before the restart')


@pytest.mark.asyncio
async def test_saved_words_and_a_resumed_turn_both_deliver_after_a_real_restart(tmp_path, monkeypatch):
    """A new gateway over the same state.db: the first turn's saved message goes out, and the turn the restart cut
    messages again from its continuation."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr('gateway.owner_identity.host_owner_subject', lambda: env.owner.subject)
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        gateway, sent, heard = [env.authority], [], []
        monkeypatch.setattr(project_tools, 'project_turn', lambda task_id: (gateway[0], task_id))

        async def model(event):
            if event.source.chat_id == second:
                heard.append(event.text)
                return finish()
            if not sent:
                env.runner._draining = True
                sent.append(await message(first, bo, 'Before'))
                execution_result.get()['result'] = {'final_response': '', 'interrupted': True, 'failed': False,
                                                    'interrupt_message': _INTERRUPT_REASON_GATEWAY_RESTART}
                return ''
            gateway[0] = messages.owner_for_home(tmp_path)[0]
            sent.append(await message(first, bo, 'After'))
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: sent and not env.store.admissions.list(session_id=first), what='the cut turn')
        assert sent[0]['status'] == 'held', sent
        monkeypatch.setattr(GatewayRunner, '_handle_message', lambda self, event: model(event))
        _, gateway[0] = await _restart(tmp_path, monkeypatch, env.authority)
        try:
            gateway[0]._schedule(SessionRef(gateway[0].profile_id, first))  # the runner's startup does this
            await async_wait_until(lambda: len(sent) == 2, what='the resumed turn')
            assert sent[1]['success'], sent
            await messages.flush(gateway[0], now=time.time() + messages.RETRY_SECONDS + 1)
            await async_wait_until(lambda: 'Before' in ''.join(heard) and 'After' in ''.join(heard), what='both')
            assert ''.join(heard).count('Before') == ''.join(heard).count('After') == 1
            assert outbox.entries(gateway[0].persistence) == []
        finally:
            gateway[0]._agent_message_watch.cancel()


@pytest.mark.asyncio
async def test_a_subagent_messages_signed_as_itself_and_reads_the_reply(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        monkeypatch.setattr(messages, 'owner_for_home', lambda home: (env.authority, asyncio_loop))
        asyncio_loop = asyncio.get_running_loop()
        steered, sent, seen = [], [], []
        record = {'subagent_id': 'sa-0-x', 'goal': 'Count the ports', 'owner_chat_id': first, 'accepting_steer': True,
                  'status': 'running', 'agent': SimpleNamespace(steer=lambda text: steered.append(text) or True)}

        def child(**args):
            with delegated_child_context():
                return json.loads(registry.dispatch('agent_message', args, task_id='sa-0-x'))

        async def model(event):
            sid = event.source.chat_id
            seen.append((sid, event.text, persisted_user_metadata_for_event(event)))
            if sid == second:
                note = cli_turn(event.message_id)['api_text']
                assert f'{first}#sa-0-x' in note and 'not from the user' in note
                sent.append(await message(sid, f'{first}#sa-0-x', 'Nine'))
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: seen and not env.store.admissions.list(session_id=first), what='the parent ended')
        assert not (await asyncio.to_thread(partial(child, action='message', name=bo, text='x')))['success']
        monkeypatch.setitem(subagents._active_subagents, 'sa-0-x', record)
        asked = await asyncio.to_thread(partial(child, action='message', name=bo, text='How many?'))
        assert asked['success'], asked
        await async_wait_until(lambda: sent, what='the answer')
        assert sent[0]['success'] and sent[0]['role'] == 'subagent', sent
        signed = seen[1][2]['agent_message']
        assert (signed['agent_name'], signed['role'], signed['session_id'], signed['subagent_id'], signed['subagent_task']) == (
            f"{ada}'s subagent", 'subagent', first, 'sa-0-x', 'Count the ports')
        turn = {'finite': False, 'unattended': False, 'yolo': False, 'display_v1': admissions(env, second)[0].payload['display_v1']}
        with worker_turn_scope({'policy': {'request_json': json.dumps({'turn_v1': turn})}, 'route': 'r', 'scope': {'execution_id': 'e'}}):
            assert worker_display_kwargs()['persist_user_display_metadata'] == {'agent_message': signed}, 'a managed worker takes it'
        assert steered and 'Nine' not in steered[0], 'an agent\'s words never ride the user\'s steer marker'
        read = await asyncio.to_thread(partial(child, action='read'))
        assert [(item['from'], item['text'], item['reply_to']) for item in read['messages']] == [(bo, 'Nine', second)]
        assert (await asyncio.to_thread(partial(child, action='read')))['messages'] == []
        listed = await asyncio.to_thread(partial(child, action='agents'))
        assert listed['you']['role'] == 'subagent'
        # It ends with a message unread: its parent's chat gets the words.
        assert (await asyncio.to_thread(partial(child, action='message', name=bo, text='Sure?')))['success']
        await async_wait_until(lambda: len(sent) == 2, what='the second answer')
        subagents._active_subagents.pop('sa-0-x')
        await messages.flush(env.authority)
        await async_wait_until(lambda: seen[-1][0] == first and len(seen) == 4, what='the parent has them')
        assert 'finished before reading' in seen[-1][1] and seen[-1][1].endswith('Nine')


def test_every_child_of_a_messaging_agent_gets_the_tool_and_no_other_agent_does():
    parent = SimpleNamespace(enabled_toolsets=['project', 'file', 'terminal'], disabled_toolsets=None, valid_tool_names=[])
    for asked in (None, ['file']):
        granted, _ = _resolve_child_toolsets(parent, asked, 'leaf')
        assert 'agent_messages' in granted and 'project' not in granted
    assert json.loads(registry.dispatch('agent_message', {'action': 'agents'}, task_id='sa-0-x'))['success'] is False


@pytest.mark.asyncio
async def test_an_idle_sender_and_an_unknown_recipient_are_refused(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        idle = await message(first, bo, 'Hello')
        assert not idle['success'] and 'running project thread' in idle['error']
        with sessions.database(env.authority) as db, write_txn(db):
            project_board.update(db, project_board.get(db, env.pid, 'screen'), status='todo')
        results = []

        async def model(event):
            sid = event.source.chat_id
            for name, text in ((bo, 'Hello'), (ada, 'Me'), ('', 'Hello'), (bo, 'x' * (messages.TEXT_LIMIT + 1))):
                results.append(await message(sid, name, text))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: len(results) == 4, what='every refusal')
        assert not any(item['success'] for item in results)
        assert 'No agent by that name' in results[0]['error']
        assert admissions(env, second) == []


@pytest.mark.asyncio
async def test_a_client_cannot_claim_to_be_an_agent(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid, _ = agent_thread(env, 'voice')
        for extra in ({'display_kind': 'agent_message'}, {'agent_message_v1': {'agent_name': 'Ada'}}):
            response = await env.viewer.dispatch({'id': 1, 'method': 'prompt.submit', 'params': {
                'session_id': sid, 'input_id': 'fake', 'text': 'Hi', **extra}})
            assert 'error' in response
        assert admissions(env, sid) == []


@pytest.mark.asyncio
async def test_every_agent_reaches_every_other_in_any_project(tmp_path, monkeypatch):
    """Thread, manager and main agent, across projects; a manager nobody opened gets its chat on the way."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        near, ada = agent_thread(env, 'voice')
        boss = (await resolve(env))['session_id']
        with projects_db.connect_closing(tmp_path / 'projects.db') as db:
            other = projects_db.create_project(db, name='Other project')
        far, bo = agent_thread(SimpleNamespace(**{**vars(env), 'pid': other}), 'screen')
        with sessions.database(env.authority) as db:
            chief, other_chief = (projects_db.get_project(db, pid).manager_name for pid in (env.pid, other))
            with write_txn(db):  # a finished thread still takes a question
                project_board.update(db, project_board.get(db, other, 'screen'), status='done')
        plan = {near: [chief, bo, far, other_chief], boss: [ada, other_chief, bo], home: [ada, boss, far]}
        sent, seen = {}, []

        async def model(event):
            sid = event.source.chat_id
            if event.text == 'Start':
                sent[sid] = [await message(sid, name, f'Hello {index}', kind='question') for index, name in enumerate(plan[sid])]
            else:
                seen.append((sid, persisted_user_metadata_for_event(event)['agent_message']['session_id'],
                             cli_turn(event.message_id)['api_text']))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        for sid in plan:
            await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='go', text='Start')
        await async_wait_until(lambda: len(seen) == 10, what='every message to run as its recipient\'s turn')
        assert all(item['success'] for items in sent.values() for item in items), sent
        assert [item['to'] for item in sent[near]] == [chief, bo, bo, other_chief]
        far_boss = sent[near][3]['session_ref'].removeprefix('@session:')
        assert sorted((to, by) for to, by, _ in seen) == sorted([
            (boss, near), (far, near), (far, near), (far_boss, near), (near, boss), (far_boss, boss), (far, boss),
            (near, home), (boss, home), (far, home)])
        said = {(to, by): text for to, by, text in seen}
        assert "this project's manager" in said[near, boss]
        assert "the user's main agent" in said[near, home]
        assert 'in the project "Sample project"' in said[far, near]


@pytest.mark.asyncio
async def test_a_message_to_a_busy_agent_waits_for_its_turn_to_end(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        release, order, sent = asyncio.Event(), [], []

        async def model(event):
            sid = event.source.chat_id
            order.append((sid, 'start'))
            if sid == first:
                sent.append(await message(sid, bo, 'When you are free'))
            elif event.text == 'Work':
                await release.wait()
            order.append((sid, 'end'))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=second, input_id='work', text='Work')
        await async_wait_until(lambda: order == [(second, 'start')], what='the recipient is busy')
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Ask')
        await async_wait_until(lambda: (first, 'end') in order, what='the sender finished without waiting')
        assert sent[0]['success'] and sent[0]['status'] == 'queued'
        assert order.count((second, 'start')) == 1
        release.set()
        await async_wait_until(lambda: order.count((second, 'end')) == 2, what='the message ran next')
        assert order[-3:] == [(second, 'end'), (second, 'start'), (second, 'end')]


@pytest.mark.asyncio
async def test_a_thread_without_a_name_is_named_when_agents_look_each_other_up(tmp_path, monkeypatch):
    """A thread from before agents had names, or one the person started from the board, still sends,
    receives and is listed."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        near, ada = agent_thread(env, 'voice')
        old = board_thread(env, 'screen')
        assert agent_name(env.authority, old) is None
        sent, listed, heard = [], [], []

        async def model(event):
            sid = event.source.chat_id
            if event.text == 'Start':
                sent.append(await message(sid, f'@session:{old}', 'Which port?'))
                listed.append(json.loads(await asyncio.to_thread(
                    project_tools._message_action, {'action': 'agents'}, sid)))
            else:
                heard.append(sid)
                if sid == old:
                    sent.append(await message(sid, ada, 'Port 9'))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=near, input_id='go', text='Start')
        await async_wait_until(lambda: len(heard) == 2, what='the unnamed thread answered')
        name = agent_name(env.authority, old)
        assert name and name != ada
        assert [(item['success'], item['to']) for item in sent] == [(True, name), (True, ada)], sent
        assert heard == [old, near]
        assert old in {item['session_id'] for item in listed[0]['agents']}
        assert agent_name(env.authority, old) == name, 'a name once given is kept'


def test_a_name_two_projects_share_asks_for_the_session_id():
    def agent(name, sid, pid, finished=False):
        return messages.Agent(name, sid, 'thread', pid, f'Project {pid}', finished)

    me = agent('Ada', 's1', 'a')
    agents = [me, agent('Bo', 's2', 'b'), agent('Bo', 's3', 'c'), agent('Cy', 's4', 'a'), agent('Cy', 's5', 'b'),
              agent('Di', 's6', 'b', True), agent('Di', 's7', 'c')]
    with pytest.raises(messages.AuthorityRefusal) as refused:
        messages._recipient(agents, me, 'bo')
    assert 's2 (Project b), s3 (Project c)' in refused.value.detail
    assert [messages._recipient(agents, me, to).session_id for to in ('s3', 'cy', 'Di')] == ['s3', 's4', 's7']


@pytest.mark.asyncio
async def test_the_main_agent_steers_a_project_thread_it_did_not_start(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr(dispatch, 'host_owner_subject', lambda: env.owner.subject)
        home = (await _resume(env.viewer))['session_id']
        stranger = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture', request_id='chat'))
        thread, _ = agent_thread(env, 'voice')
        results, seen = [], []

        async def model(event):
            if event.source.chat_id == home:
                for sid in (f'@session:{thread}', stranger.session_id):
                    results.append(await asyncio.to_thread(_tool, env.authority, env.runner, event,
                                                           {'session_id': sid, 'text': 'Use port 9'}, name='home_steer'))
            else:
                seen.append((event.source.chat_id, event.text))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='go', text='Tell the voice thread port 9')
        await async_wait_until(lambda: len(results) == 2 and seen, what='the thread took the words')
        assert 'error' not in results[0], results
        assert 'project thread' in results[1]['error'], 'an ordinary chat is not an assignment'
        (sid, text), = seen
        assert sid == thread and text.startswith('From ') and text.endswith('Use port 9')


@pytest.mark.asyncio
async def test_agents_find_each_other_and_an_assignment_outside_projects_takes_part(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        near, ada = agent_thread(env, 'voice')
        _, done = agent_thread(env, 'screen')
        with sessions.database(env.authority) as db, write_txn(db):
            project_board.update(db, project_board.get(db, env.pid, 'screen'), status='done')
        loose = (await sessions.create_task_chat(env.authority, env.owner, 'loose', None)).session_id
        name = agent_name(env.authority, loose)
        env.store.state_meta.set(dispatch._ACTIVE, json.dumps({loose: {
            'principal': env.owner.subject, 'request_id': 'loose', 'title': 'Loose', 'phase': 'new'}}))
        assert MESSAGING_NOTE in sessions.project_guidance(env.authority, loose)
        assert MESSAGING_NOTE in sessions.project_guidance(env.authority, near)
        found, sent, heard = {}, [], []

        async def model(event):
            sid = event.source.chat_id
            if event.text == 'Start':
                for key, project in (('all', ''), ('one', 'sample project'), ('none', 'Nowhere')):
                    found[key] = json.loads(await asyncio.to_thread(
                        project_tools._message_action, {'action': 'agents', 'name': project}, sid))
                sent.append(await message(sid, name, 'Which file?'))
            else:
                heard.append((sid, cli_turn(event.message_id)['api_text']))
                if sid == loose:
                    sent.append(await message(sid, near, 'That one'))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=near, input_id='go', text='Start')
        await async_wait_until(lambda: len(heard) == 2, what='the assignment answered')
        assert found['all']['you'] == {'agent_name': ada, 'session_id': near, 'role': 'thread', 'project': 'Sample project'}
        listed = {item['agent_name']: item for item in found['all']['agents']}
        assert listed[name]['session_id'] == loose and listed[name]['state'] == 'idle'
        assert {item['role'] for item in listed.values()} == {'main', 'manager', 'thread'}
        assert home in {item['session_id'] for item in listed.values()}
        assert not {ada, done} & set(listed)
        assert [item['role'] for item in found['one']['agents']] == ['manager', 'thread']  # finished ones, when named
        assert found['one']['agents'][1]['agent_name'] == done and found['none']['agents'] == []
        assert [item['success'] for item in sent] == [True, True], sent
        assert (sent[0]['session_id'], sent[0]['role']) == (loose, 'thread') and 'project' not in sent[0]
        assert [sid for sid, _ in heard] == [loose, near]
        assert "main agent's assignments" in heard[1][1]


def test_the_sender_keeps_a_typed_record_live_and_after_a_reload():
    result = json.dumps({'success': True, 'to': 'Bo', 'session_ref': '@session:s2', 'session_id': 's2', 'role': 'thread',
                         'project': 'Other', 'status': 'queued'})
    sent = [{'call': 0, 'agent_name': 'Bo', 'session_id': 's2', 'status': 'queued', 'role': 'thread', 'project': 'Other'}]
    assert _tool_complete_payload('c1', 'desktop_project', {}, result)['agent_messages_sent'] == sent
    # A bridged call: the transcript keeps ``tool_call``, the row knows the tool that ran.
    call = {'id': 'c1', 'type': 'function', 'function': {'name': 'tool_call', 'arguments': '{}'}}
    row, = [item for item in _history_to_messages([
        {'role': 'assistant', 'content': '', 'tool_calls': [call]},
        make_tool_result_message('desktop_project', result, 'c1')]) if item['role'] == 'tool']
    assert row['display_metadata']['agent_messages_sent'] == sent
    for name, text in (('desktop_project', '{"success": false, "error": "No agent"}'), ('desktop_project', 'broken'),
                       ('desktop_project', '{"success": true, "id": "p"}'), ('terminal', result)):
        assert 'agent_messages_sent' not in _tool_complete_payload('c1', name, {}, text)
        assert 'display_metadata' not in make_tool_result_message(name, text, 'c1')
