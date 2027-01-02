"""New work from an agent lands in a new thread; a thread's own unfinished work, and the person, still reach the old one."""
import asyncio
import dataclasses
from contextlib import asynccontextmanager
import json
import threading
from types import SimpleNamespace

import pytest

from agent.turn_iteration_prep import _inject_pending_steer
from agent.interrupt_control import InterruptControlMixin
from agent.tool_executor import _registered_tool_worker
from gateway import agent_outbox as outbox, asks, session_agent_message as messages, project_board_sessions as sessions, session_home_dispatch as home
from gateway import session_project_manager_supervisor as supervisor, session_project_manager_tools as manager, thread_reuse
from gateway.session_ancillary import physical_target
from gateway.session_authority import SessionAuthority, admission_row
from gateway.session_contract import SessionRef
from gateway.session_restart_resume import latest_attempt
from gateway.session_results import execution_result
from hermes_cli import project_board
from hermes_cli.sqlite_util import write_txn
from persistence.conversation.usage import UsageDelta
from tests.fixtures.storage_seed import seed_messages
from persistence.core.errors import AuthorityRefusal
from gateway.session_cli_turn import cli_turn
from tests.gateway.test_agent_message import agent_thread, finish, message, tool, use_owner
from tests.gateway.test_home_dispatch import _stop, _tool, rpc
from tests.gateway.test_project_manager import project_gateway, resolve, tool_call
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.gateway.test_unviewed_completion_notes import _restart
from terminal_backends.process_registry import process_registry
from tests.waiting import async_wait_until
from tests.gateway.thread_routing_fixtures import seed_thread_subscription
from tools.terminal_tool import terminal_tool

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')
OPEN_PR = json.dumps({'number': 7, 'repo': 'example/test', 'state': 'OPEN', 'detail': 'open, clean, checks: success'})


@asynccontextmanager
async def manager_with_thread(tmp_path, monkeypatch):
    """A manager that runs each tool call it is sent, and one thread it started, whose first turn has ended."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(supervisor, '_WINDOW', 3600)
        parent = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=parent, include_inventory=False)
        seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        results, received, calls = [], [], []

        async def model(event):
            sid = event.source.chat_id
            if sid == parent:
                try:
                    results.append(await calls[-1](event))
                except Exception as exc:
                    results.append(exc)
                return 'Sent.'
            received.append((sid, event.text))
            seed_messages(env.store, sid, {'role': 'user', 'content': event.text},
                          {'role': 'assistant', 'content': 'Checked.'})
            execution_result.get()['result'] = {'final_response': 'Checked.', 'failed': False}
            return 'Checked.'

        env.runner._handle_message = model

        async def turn(call):
            calls.append(call)
            done = len(results)
            await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id=f'turn-{done}', text=f'Turn {done}')
            await async_wait_until(lambda: len(results) > done, what='the tool result')
            await async_wait_until(lambda: not env.store.admissions.list(session_id=parent), what='the turn settled')
            if isinstance(results[-1], Exception):
                raise results[-1]
            return results[-1]

        async def tool(name, repeat=1, **args):
            async def call(event):
                return [await asyncio.to_thread(tool_call, env, event, name, args) for _ in range(repeat)]
            out = await turn(call)
            return out if repeat > 1 else out[0]

        def card(sid, **changes):
            with sessions.database(env.authority) as db, write_txn(db):
                row = db.execute('SELECT * FROM project_cards WHERE session_id=?', (sid,)).fetchone()
                return dict(project_board.update(db, row, **changes) if changes else row)

        async def settled(sid):
            await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='the thread settled')

        def calls_made(sid, count):
            target = physical_target(env.authority, SessionRef(env.authority.profile_id, sid))
            env.store.usage.queue_usage(target, UsageDelta(api_call_count=count))
            env.store.usage.flush_usage()

        first = await tool('project_thread', title='Check fixtures', brief='Inspect the fixture.')
        sid = first['session_id']
        await settled(sid)
        yield SimpleNamespace(env=env, sid=sid, parent=parent, tool=tool, turn=turn, card=card, settled=settled,
                              received=received, calls_made=calls_made)


class Agent(InterruptControlMixin):
    _execution_thread_id = None


def texts(ctx, sid):
    return [text for target, text in ctx.received if target == sid]


@pytest.mark.asyncio
async def test_new_work_for_a_finished_thread_starts_one_new_thread_and_the_person_still_reaches_the_old(
        tmp_path, monkeypatch):
    async with manager_with_thread(tmp_path, monkeypatch) as ctx:
        ctx.card(ctx.sid, status='done', completed_by='agent', completed_seq=99)
        one, again = await ctx.tool('project_send', repeat=2, session_id=ctx.sid, text='Add a second fixture.')
        new = one['session_id']
        assert new != ctx.sid and one['new_thread'] and one['session_ref'] == f'@session:{new}'
        assert one['earlier_session_ref'] == f'@session:{ctx.sid}'
        assert again['session_id'] == new
        await ctx.settled(new)
        brief, = texts(ctx, new)
        assert 'Add a second fixture.' in brief and f'@session:{ctx.sid}' in brief
        assert len(texts(ctx, ctx.sid)) == 1 and ctx.card(ctx.sid)['status'] == 'done'
        ctx.calls_made(ctx.sid, 900)
        await rpc(ctx.env.viewer, 'prompt.submit', session_id=ctx.sid, input_id='mine', text='One more thing here.')
        await async_wait_until(lambda: len(texts(ctx, ctx.sid)) == 2, what='the person reaches the old thread')
        assert texts(ctx, ctx.sid)[1].endswith('One more thing here.')


@pytest.mark.asyncio
async def test_reopening_a_finished_card_starts_a_new_thread_once(tmp_path, monkeypatch):
    async with manager_with_thread(tmp_path, monkeypatch) as ctx:
        cid = ctx.card(ctx.sid, status='done', completed_by='agent', completed_seq=99)['id']
        one, again = await ctx.tool('project_board', repeat=2, action='reopen', card=cid, body='Cover the blue one.')
        assert one['new_thread'] and one['session_id'] == again['session_id'] != ctx.sid
        await ctx.settled(one['session_id'])
        brief, = texts(ctx, one['session_id'])
        assert 'Cover the blue one.' in brief and 'Inspect the fixture.' in brief and f'@session:{ctx.sid}' in brief
        assert ctx.card(ctx.sid)['status'] == 'done' and len(texts(ctx, ctx.sid)) == 1


@pytest.mark.asyncio
async def test_the_main_agents_message_to_a_finished_thread_starts_a_new_one(tmp_path, monkeypatch):
    async with manager_with_thread(tmp_path, monkeypatch) as ctx:
        ctx.card(ctx.sid, status='done', completed_by='agent', completed_seq=99)
        authority = ctx.env.authority

        async def steer(event):
            row = next(row for row in ctx.env.store.admissions.list(session_id=ctx.parent) if row.status == 'started')
            return await home._steer_project_thread(
                authority, SessionRef(authority.profile_id, ctx.parent), admission_row(row),
                authority.executing[ctx.parent], ctx.env.owner.subject, ctx.sid, 'Write the summary.')
        result = await ctx.turn(steer)
        assert result['new_thread'] and result['session_id'] != ctx.sid
        assert ctx.card(result['session_id'])['title'] == ctx.card(ctx.sid)['title'], 'it takes over the same work'


@pytest.mark.asyncio
@pytest.mark.parametrize('state,calls,kind,reused', [
    ('idle', 100, None, True), ('idle', 101, None, False), ('idle', 101, 'correction', True),
    ('background', 900, None, True), ('background', 900, 'handoff', False), ('background', 100, 'handoff', True),
    *((state, 900, kind, kind != 'handoff') for state in ('asked', 'needs_you', 'open_pr')
      for kind in ('result', 'correction', 'handoff')),
    *((state, 900, None, None) for state in ('asked', 'needs_you', 'open_pr')),
])
async def test_a_long_thread_takes_only_its_own_unfinished_work(tmp_path, monkeypatch, state, calls, kind, reused):
    """*reused* None: an unmarked message could be either, so the sender is asked rather than guessed for."""
    async with manager_with_thread(tmp_path, monkeypatch) as ctx:
        if state == 'open_pr':
            ctx.card(ctx.sid, status='pr_open', pr=OPEN_PR)
        if state in {'asked', 'needs_you'}:
            turn, = ctx.env.store.admissions.list(session_id=ctx.sid, pending_only=False)
            asks.create(ctx.env.store, session_id=ctx.sid, seq=turn.seq, kind='question', text='Which fixture?',
                        why='Two exist.', project_id=ctx.env.pid,
                        level='person' if state == 'needs_you' else 'manager')
        if state == 'background':
            ctx.env.authority.compute_owners = {ctx.sid}
        ctx.calls_made(ctx.sid, calls)
        result = await ctx.tool('project_send', session_id=ctx.sid, text='Use the blue fixture.', **({'kind': kind} if kind else {}))
        if reused is None:
            assert 'kind' in result['error'] and len(texts(ctx, ctx.sid)) == 1
            return
        assert (result['session_id'] == ctx.sid) is reused, result
        assert ('new_thread' in result) is not reused
        await ctx.settled(result['session_id'])
        assert (texts(ctx, ctx.sid)[1:] == ['Use the blue fixture.']) is reused


@pytest.mark.asyncio
@pytest.mark.parametrize('restarted', [False, True])
async def test_a_repeated_send_keeps_its_destination_when_the_old_card_reopens_in_between(
        tmp_path, monkeypatch, restarted):
    async with manager_with_thread(tmp_path, monkeypatch) as ctx:
        ctx.card(ctx.sid, status='done', completed_by='agent', completed_seq=99)
        authority, store, start = ctx.env.authority, ctx.env.store, manager.start_thread

        async def reopened_first(*args, **kwargs):
            # The old thread's lock is free here and no child exists yet.
            monkeypatch.setattr(manager, 'start_thread', start)
            ctx.card(ctx.sid, status='running', completed_by=None, completed_seq=None)
            raise AuthorityRefusal('session_busy')
        monkeypatch.setattr(manager, 'start_thread', reopened_first)
        request = manager.Send(session_id=ctx.sid, text='Add a second fixture.')

        async def send_twice(event):
            row = admission_row(next(row for row in store.admissions.list(session_id=ctx.parent)
                                     if row.status == 'started'))
            args = authority, SessionRef(authority.profile_id, ctx.parent)
            with pytest.raises(AuthorityRefusal):
                await manager.send(*args, row, authority.executing[ctx.parent], request)
            if restarted:
                # The continuation is another admission, which names the one it continues.
                real = thread_reuse.original_id
                monkeypatch.setattr(manager, 'check_claim', lambda *_: None)
                again = {**row, 'admission_id': 'continuation',
                         'payload': {**row['payload'], 'restart_resume_v1': {'of': row['admission_id']}}}
                assert real(store, again['admission_id'], again['payload']) == row['admission_id']
                row = again
            return await manager.send(*args, row, authority.executing[ctx.parent], request)
        result = await ctx.turn(send_twice)
        assert result['new_thread'] and result['session_id'] != ctx.sid
        await ctx.settled(result['session_id'])
        assert len(texts(ctx, result['session_id'])) == 1
        assert len(texts(ctx, ctx.sid)) == 1, 'the reopened thread never gets the same words'


@pytest.mark.asyncio
@pytest.mark.parametrize('state', ['long', 'done'])
async def test_a_busy_thread_takes_a_correction_once_and_a_handoff_starts_a_new_one(tmp_path, monkeypatch, state):
    """*done*: the card was marked done and another turn is under way since."""
    async with manager_with_thread(tmp_path, monkeypatch) as ctx:
        if state == 'long':
            ctx.calls_made(ctx.sid, 900)
        authority, inner = ctx.env.authority, ctx.env.runner._handle_message
        release, adopted = asyncio.Event(), asyncio.Event()

        async def model(event):
            if event.source.chat_id == ctx.sid:
                authority.adopt_agent(ctx.sid, authority.executing[ctx.sid], agent)
                adopted.set()
                await release.wait()
            return await inner(event)
        ctx.env.runner._handle_message = model
        agent = Agent()
        try:
            await rpc(ctx.env.viewer, 'prompt.submit', session_id=ctx.sid, input_id='mine', text='Keep going.')
            await asyncio.wait_for(adopted.wait(), 10)
            if state == 'done':
                ctx.card(ctx.sid, status='done', completed_by='agent', completed_seq=99)
            new = await ctx.tool('project_send', session_id=ctx.sid, text='Build the other page.', kind='handoff')
            assert new.get('new_thread') and new['session_id'] != ctx.sid, new
            assert getattr(agent, '_pending_steer', None) is None
            await ctx.settled(new['session_id'])
            one, again = await ctx.tool('project_send', repeat=2, session_id=ctx.sid, text='Use the blue fixture.')
            assert agent._pending_steer == 'Use the blue fixture.'
        finally:
            release.set()
        assert one['status'] == 'queued' and one == again and 'new_thread' not in one
        await ctx.settled(ctx.sid)
        assert len(texts(ctx, new['session_id'])) == 1
        assert not any('Build the other page.' in text for text in texts(ctx, ctx.sid))


@pytest.mark.asyncio
@pytest.mark.parametrize('coordinator', ['manager', 'home'])
@pytest.mark.parametrize('read', [True, False])
async def test_a_correction_replayed_after_a_restart_is_never_delivered_twice(tmp_path, monkeypatch, coordinator, read):
    """The gateway died after the running turn was handed the words and before the coordinator saved its tool result."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr(home, 'host_owner_subject', lambda: env.owner.subject)
        monkeypatch.setattr(home, '_start_supervisor', lambda authority: None)
        monkeypatch.setattr(home, '_check_claim', lambda *_: None)
        monkeypatch.setattr(manager, 'check_claim', lambda *_: None)
        parent = (await (resolve(env) if coordinator == 'manager' else _resume(env.viewer)))['session_id']
        sid, _ = agent_thread(env, 'voice')
        agent, running, heard = Agent(), asyncio.Event(), []

        async def model(event):
            if event.source.chat_id == sid:
                env.authority.adopt_agent(sid, env.authority.executing[sid], agent)
                running.set()
                await asyncio.Event().wait()
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='ask', text='Tell it')
        await async_wait_until(lambda: not env.store.admissions.list(session_id=parent), what='the coordinator turn')
        turn = admission_row(env.store.admissions.list(session_id=parent, pending_only=False)[-1])
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='work', text='Work')
        await asyncio.wait_for(running.wait(), 10)
        work, = env.store.admissions.list(session_id=sid)
        task = {'principal': env.owner.subject, 'request_id': work.request_id, 'title': 'Work', 'phase': 'started'}

        async def correct(authority, row):
            args = authority, SessionRef(authority.profile_id, parent), row, None
            if coordinator == 'home':
                return await home._steer_assignment(*args, env.owner.subject, sid, task, 'Use the blue one.', 'correction')
            actor = messages.SessionActor(env.owner.subject, authority.profile_id,
                                          manager._CAPABILITIES | {'session:control'}, 'test')
            digest = thread_reuse.digest(authority.persistence, row, sid, 'Use the blue one.')
            return await manager.send_to_thread(*args, actor, env.pid, sid, 'Use the blue one.',
                                                manager.SEND_REQUEST_PREFIX + digest, 'correction')
        assert (await correct(env.authority, turn))['status'] == 'queued'
        assert 'Use the blue one.' in str(agent._pending_steer)
        if read:
            rows = [{'role': 'tool', 'content': 'Looked.'}]
            _inject_pending_steer(agent, rows, agent._drain_pending_steer())
            seed_messages(env.store, sid, rows[-1])

        runner, authority = await _restart(tmp_path, monkeypatch, env.authority)

        async def later(event):
            heard.append((event.source.chat_id, event.text))
            return finish()
        runner._handle_message = later
        again = {**turn, 'admission_id': 'continuation',
                 'payload': {**turn['payload'], 'restart_resume_v1': {'of': turn['admission_id']}}}
        try:
            one, two = await correct(authority, again), await correct(authority, again)
            assert one['status'] == two['status'] == 'queued' and 'new_thread' not in one
            rows = [row for row in authority.persistence.admissions.list(session_id=sid, pending_only=False)
                    if row.request_id.startswith(('home-steer:', manager.SEND_REQUEST_PREFIX))]
            assert [(row.status, row.outcome) for row in rows] == [('terminal', 'steered') if read else ('queued', None)]
            if coordinator == 'home':
                followed, _ = home._read_task(authority.persistence, sid, {**task, 'request_id': rows[0].request_id})
                # The interrupted turn read the words, so the turn continuing it holds the outcome.
                carrier = authority.persistence.admissions.get(admission_id=work.admission_id)
                continued, _ = latest_attempt(authority.persistence, carrier)
                assert followed.admission_id == (continued if read else rows[0]).admission_id
        finally:
            if watch := getattr(authority, '_agent_message_watch', None):
                watch.cancel()


@pytest.mark.asyncio
@pytest.mark.parametrize('coordinator', ['manager', 'home'])
async def test_a_coordinators_correction_does_not_wait_for_a_running_command(tmp_path, monkeypatch, coordinator):
    """The thread waits on one long terminal command: a correction moves it to the background, alive, and is read. An
    agent's message does not, and its sender is told what would."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr(home, 'host_owner_subject', lambda: env.owner.subject)
        parent = (await (resolve(env) if coordinator == 'manager' else _resume(env.viewer)))['session_id']
        sid, name = agent_thread(env, 'voice')
        agent, sent, results = Agent(), [], []
        agent._tool_worker_threads, agent._tool_worker_threads_lock = set(), threading.Lock()

        def command():
            with _registered_tool_worker(agent):
                return json.loads(terminal_tool("python3 -c 'import time; time.sleep(60)'", task_id='busy-thread', timeout=90))

        async def model(event):
            if event.source.chat_id == sid:
                env.authority.adopt_agent(sid, env.authority.executing[sid], agent)
                results.append(await asyncio.to_thread(command))
                results.append(agent._drain_pending_steer())
            elif not sent:
                sent.append(await message(parent, name, 'Which port?', kind='question'))
                await asyncio.sleep(1)
                assert not results, 'an agent message leaves the command alone'
                args = {'session_id': sid, 'text': 'Pause the tests.'}
                sent.append(await (asyncio.to_thread(tool_call, env, event, 'project_send', args) if coordinator == 'manager' else
                                   asyncio.to_thread(_tool, env.authority, env.runner, event, args, name='home_steer')))
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='work', text='Work')
        await async_wait_until(lambda: agent._tool_worker_threads, what='the command runs')
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='ask', text='Tell it to pause')
        await async_wait_until(lambda: len(results) == 2, timeout=20, what='the thread reads the correction')
        try:
            assert results[0]['status'] == 'yielded_to_background' and 'Pause the tests.' in results[1], results
            assert {'manager': 'project_send', 'home': 'home_steer'}[coordinator] in sent[0]['note'], sent
            assert process_registry.poll(results[0]['session_id'])['status'] == 'running'
        finally:
            process_registry.kill_process(results[0]['session_id'])


@pytest.mark.asyncio
@pytest.mark.parametrize('reads', [True, False])
async def test_the_answer_to_an_ask_reaches_the_turn_that_waits_for_it(tmp_path, monkeypatch, reads):
    """A thread asks its manager and goes on with a long command. The answer moves the command to the background and
    is read in the same turn, signed by the manager. Unread, it is the thread's next turn, once."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        parent = (await resolve(env))['session_id']
        sid, name = agent_thread(env, 'voice')
        agent, seen, sent = Agent(), [], []
        agent._tool_worker_threads, agent._tool_worker_threads_lock = set(), threading.Lock()

        def command():
            with _registered_tool_worker(agent):
                return json.loads(terminal_tool("python3 -c 'import time; time.sleep(60)'", task_id='asker', timeout=90))

        async def model(event):
            if event.source.chat_id == parent:
                ask, = asks.listed(env.store)
                sent.append(await message(parent, name, 'Yes, start it once.', kind='result', ask=ask['id']))
                return finish()
            seen.append(event.text)
            if len(seen) == 1:
                env.authority.adopt_agent(sid, env.authority.executing[sid], agent)
                asks.create(env.store, session_id=sid, seq=1, kind='question', text='May I start it?', why='It is his call.',
                            level='manager', project_id=env.pid)
                seen.append(await asyncio.to_thread(command))
                await messages.flush(env.authority)  # the loop's pass does not take it from the turn that still runs
                if reads:
                    seen.append(agent._drain_pending_steer())
                    seen.append(await tool(sid, action='read'))
                    seen.append(await tool(sid, action='read'))
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='work', text='Work')
        await async_wait_until(lambda: agent._tool_worker_threads, what='the command runs')
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='ask', text='Answer it')
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), timeout=20, what='the thread ended its turn')
        process_registry.kill_process(seen[1]['session_id'])
        assert seen[1]['status'] == 'yielded_to_background', seen
        assert sent[0]['status'] == 'queued' and 'read it at their next step' in sent[0]['note'], sent
        assert asks.listed(env.store) == []
        await messages.flush(env.authority)
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='settled')
        if reads:
            assert 'not the user' in seen[2] and 'Yes, start it once.' not in seen[2], 'only the notice speaks as a steer'
            assert [item['text'] for item in seen[3]['messages']] == ['Yes, start it once.'] and 'approve nothing' in seen[3]['note']
            assert seen[4]['messages'] == [] and len(seen) == 5, 'read once, and no turn of its own'
        else:
            assert len(seen) == 3 and seen[2].endswith('Yes, start it once.'), seen
            assert agent._drain_pending_steer() is None, 'the unread notice never reaches a later turn'


@pytest.mark.asyncio
async def test_messages_for_a_thread_at_work_never_queue_and_are_read_together(tmp_path, monkeypatch):
    """Two messages from another thread: one notice, both read signed in the running turn, and what is sent back counts
    as the next message of their exchange, so two threads at work cannot keep each other going without end."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        agent, said, ready, wrote = Agent(), {}, asyncio.Event(), asyncio.Event()

        async def model(event):
            sid = event.source.chat_id
            if sid == first and 'work' not in said:
                env.authority.adopt_agent(sid, env.authority.executing[sid], agent)
                said['work'] = event.text
                ready.set()
                await wrote.wait()
                said['notice'] = agent._drain_pending_steer()
                said['read'] = await tool(sid, action='read')
                said['reply'] = await message(sid, bo, 'Port 9', kind='result')
            elif sid == second and 'sent' not in said:
                said['sent'] = [await message(sid, ada, text, kind='question') for text in ('Which port?', 'Which host?')]
                said['queued'] = [row.status for row in env.store.admissions.list(session_id=first)]
                wrote.set()
            elif sid == second:
                said['back'] = cli_turn(event.message_id)['turn_author']['hops']
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='work', text='Work')
        await ready.wait()
        await rpc(env.viewer, 'prompt.submit', session_id=second, input_id='ask', text='Ask it')
        await async_wait_until(lambda: 'back' in said, what='the reply arrived')
        assert [item['status'] for item in said['sent']] == ['queued', 'queued'], said
        assert said['queued'] == ['started'], 'nothing waits in the thread\'s queue'
        assert said['notice'].count('From the gateway') == 1 and 'Which' not in said['notice']
        assert [(item['from'], item['text']) for item in said['read']['messages']] == [(bo, 'Which port?'), (bo, 'Which host?')]
        assert said['back'] == 2
        await messages.flush(env.authority)
        assert not env.store.admissions.list(session_id=first) and len(env.store.admissions.list(session_id=first, pending_only=False)) == 1


@pytest.mark.asyncio
async def test_an_agents_message_hands_no_new_work_to_a_finished_thread(tmp_path, monkeypatch):
    """Only a handoff, or a message that says no kind, is new work. Writing back to whoever wrote is no exception."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        kept, results, heard, back = ('question', 'blocker', 'result', 'fyi'), {}, [], []

        def finished(cid, status='done'):
            with sessions.database(env.authority) as db, write_txn(db):
                project_board.update(db, project_board.get(db, env.pid, cid), status=status)

        async def model(event):
            sid = event.source.chat_id
            if sid == first and event.text == 'Start':
                finished('screen')
                for kind in (None, 'handoff', 'correction', *kept):
                    results[kind] = await message(first, bo, f'Words {kind}', kind=kind)
            elif sid == second and not back:
                await async_wait_until(lambda: not env.store.admissions.list(session_id=first), what='the sender ends')
                finished('voice')
                back.append(await message(second, ada, 'Now also build the other page.'))
                back.append(await message(second, ada, 'It is port 9.', kind='result'))
            elif sid == second:
                heard.append(event.text)
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: len(results) == 7 and len(back) == 2, what='every message')
        for kind in (None, 'handoff', 'correction'):
            assert not results[kind]['success'] and 'needs a new thread' in results[kind]['error'], kind
        assert f'@session:{second}' in results[None]['error'] and 'kind' in results[None]['error']
        assert all(results[kind]['success'] for kind in kept), results
        assert results['fyi']['status'] == 'held', 'an FYI passes and wakes nobody, by the one field'
        assert not back[0]['success'] and back[1]['success'], back


@pytest.mark.asyncio
async def test_a_message_repeated_by_the_turn_that_continues_its_sender_is_sent_once(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        calling, turns, sent = messages.calling, [], []

        async def continued(*args, **kwargs):
            turn, *rest = await calling(*args, **kwargs)
            turns.append(turn)
            if len(turns) > 1:
                turn = dataclasses.replace(turn, admission_id='continuation', payload={
                    **turn.payload, 'restart_resume_v1': {'of': turn.admission_id}})
            return (turn, *rest)
        monkeypatch.setattr(messages, 'calling', continued)

        async def model(event):
            if event.source.chat_id == first:
                for _ in range(2):
                    sent.append(await message(first, bo, 'Which port?', kind='question'))
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: len(sent) == 2, what='both sends')
        assert sent[0]['success'] and sent[1]['note'] == 'Already sent in this turn.', sent
        assert len(env.store.admissions.list(session_id=second, pending_only=False)) == 1
        assert outbox.entries(env.store) == []


@pytest.mark.asyncio
@pytest.mark.parametrize('reported', [False, True])
async def test_home_work_for_a_finished_assignment_starts_one_linked_assignment(tmp_path, monkeypatch, reported):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr(home, 'host_owner_subject', lambda: env.owner.subject)
        if not reported:
            monkeypatch.setattr(home, '_start_supervisor', lambda authority: None)
        parent = (await _resume(env.viewer))['session_id']
        seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        results, received, calls = [], [], []

        async def model(event):
            sid = event.source.chat_id
            if sid != parent:
                received.append((sid, event.text))
            elif not event.internal:
                name, args, repeat = calls.pop()
                results.append([await asyncio.to_thread(_tool, env.authority, env.runner, event, args, name=name)
                                for _ in range(repeat)])
            return finish()
        env.runner._handle_message = model

        async def tool(name, args, repeat=1):
            calls.append((name, args, repeat))
            done = len(results)
            await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id=f'turn-{done}', text=f'Turn {done}')
            await async_wait_until(lambda: len(results) > done, what='the tool result')
            return results[-1]
        try:
            (first,) = await tool('home_dispatch', dict(title='Check it', brief='Check the sample.'))
            sid = first['session_id']
            await async_wait_until(lambda: received and not env.store.admissions.list(session_id=sid), what='it ends')
            if reported:
                await async_wait_until(lambda: sid not in home._active(env.store), timeout=30, what='Home was told')
            one, again = await tool('home_steer', dict(session_id=sid, text='Alex says: "check the other one".'), 2)
            assert one.get('new_thread') and one['session_id'] == again['session_id'] != sid, one
            await async_wait_until(lambda: len(received) == 2, what='the new assignment runs')
            assert received[1][0] == one['session_id']
            assert 'check the other one' in received[1][1] and f'@session:{sid}' in received[1][1]
            assert env.store.sessions.get(one['session_id']).title == 'Check it #2', 'not "Alex says"'
        finally:
            await _stop(env.authority)


@asynccontextmanager
async def home_with_running_assignment(tmp_path, monkeypatch, project):
    """Home, and one assignment it started (in the project or outside any) whose first turn runs until released."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr(home, 'host_owner_subject', lambda: env.owner.subject)
        parent = (await _resume(env.viewer))['session_id']
        seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        results, received, reports, calls, release = [], [], [], [], asyncio.Event()

        async def model(event):
            sid = event.source.chat_id
            if sid == parent and event.internal:
                reports.append(event.text)
            elif sid == parent:
                name, args = calls.pop()
                results.append(await asyncio.to_thread(_tool, env.authority, env.runner, event, args, name=name))
            else:
                received.append((sid, event.text))
                if len(received) == 1:
                    await release.wait()
                reply = f'Outcome {len(received)}.'
                execution_result.get()['result'] = {'final_response': reply, 'failed': False}
                return reply
            return finish()
        env.runner._handle_message = model

        async def tool(name, **args):
            calls.append((name, args))
            done = len(results)
            await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id=f'turn-{done}', text=f'Turn {done}')
            await async_wait_until(lambda: len(results) > done, what='the tool result')
            return results[-1]
        try:
            first = await tool('home_dispatch', title='Check it', brief='Check the sample.',
                               **({'project': env.pid} if project else {}))
            await async_wait_until(lambda: received, what='the assignment runs')
            yield SimpleNamespace(env=env, store=env.store, sid=first['session_id'], parent=parent, tool=tool, received=received,
                                  reports=reports, release=release)
        finally:
            release.set()
            await _stop(env.authority)


@pytest.mark.asyncio
@pytest.mark.parametrize('project', [True, False])
async def test_home_hears_the_outcome_of_a_correction_that_ran_as_the_next_turn(tmp_path, monkeypatch, project):
    async with home_with_running_assignment(tmp_path, monkeypatch, project) as ctx:
        # The running turn never gets an agent to take the words, so they wait for the next one.
        sent = await ctx.tool('home_steer', session_id=ctx.sid, text='Use the blue one.', kind='correction')
        assert sent['session_id'] == ctx.sid and 'new_thread' not in sent, sent
        ctx.release.set()
        await async_wait_until(lambda: ctx.reports, timeout=30, what='Home is told')
        assert [sid for sid, _ in ctx.received] == [ctx.sid, ctx.sid] and 'Use the blue one.' in ctx.received[1][1]
        assert 'Outcome 2.' in ctx.reports[0] and 'Outcome 1.' not in ctx.reports[0]
        await async_wait_until(lambda: ctx.sid not in home._active(ctx.store), what='the assignment is settled')
        # Reported and idle since, its unfinished work is still Home's to follow.
        if project:
            await ctx.tool('home_steer', session_id=ctx.sid, text='Now the red one.', kind='correction')
            await async_wait_until(lambda: len(ctx.reports) == 2, timeout=30, what='Home is told again')
            assert 'Outcome 3.' in ctx.reports[1]


@pytest.mark.asyncio
@pytest.mark.parametrize('project', [True, False])
async def test_home_follows_new_work_handed_to_its_long_running_assignment_in_a_new_one(tmp_path, monkeypatch, project):
    async with home_with_running_assignment(tmp_path, monkeypatch, project) as ctx:
        target = physical_target(ctx.env.authority, SessionRef(ctx.env.authority.profile_id, ctx.sid))
        ctx.store.usage.queue_usage(target, UsageDelta(api_call_count=900))
        ctx.store.usage.flush_usage()
        new = await ctx.tool('home_steer', session_id=ctx.sid, text='Build the other page.', kind='handoff', title='Other page')
        assert new.get('new_thread') and new['session_id'] != ctx.sid, new
        assert ctx.store.sessions.get(new['session_id']).title == 'Other page'
        assert (ctx.store.sessions.get(new['session_id']).project_id or '') == (ctx.env.pid if project else '')
        await async_wait_until(lambda: any('Outcome 2.' in text for text in ctx.reports), timeout=30, what='the new outcome')
        assert ctx.received[1][0] == new['session_id'] and f'@session:{ctx.sid}' in ctx.received[1][1]
        assert ctx.sid in home._active(ctx.store), 'the running assignment is still followed'


@pytest.mark.asyncio
async def test_a_correction_lost_before_it_was_saved_leaves_home_following_the_running_turn(tmp_path, monkeypatch):
    async with home_with_running_assignment(tmp_path, monkeypatch, True) as ctx:
        running, = ctx.store.admissions.list(session_id=ctx.sid)
        await home._track(ctx.env.authority, ctx.store, ctx.sid, ctx.env.owner.subject, 'home-steer:never-saved', 'Check it',
                          before=running.request_id)
        ctx.release.set()
        await async_wait_until(lambda: ctx.reports, timeout=30, what='Home is told')
        assert 'Outcome 1.' in ctx.reports[0]
