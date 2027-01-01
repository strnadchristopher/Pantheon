"""New work from an agent lands in a new thread; a thread's own unfinished work, and the person, still reach the old one."""
import asyncio
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace

import pytest

from gateway import asks, project_board_sessions as sessions, session_home_dispatch as home
from gateway import session_project_manager_supervisor as supervisor, session_project_manager_tools as manager, thread_reuse
from gateway.session_ancillary import physical_target
from gateway.session_authority import SessionAuthority, admission_row
from gateway.session_contract import SessionRef
from gateway.session_results import execution_result
from hermes_cli import project_board
from hermes_cli.sqlite_util import write_txn
from persistence.conversation.usage import UsageDelta
from tests.fixtures.storage_seed import seed_messages
from persistence.core.errors import AuthorityRefusal
from tests.gateway.test_agent_message import agent_thread, finish, message, use_owner
from tests.gateway.test_home_dispatch import _stop, _tool, rpc
from tests.gateway.test_project_manager import project_gateway, resolve, tool_call
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.waiting import async_wait_until
from tests.gateway.thread_routing_fixtures import seed_thread_subscription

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
        assert ctx.card(result['session_id'])['title'] == 'Write the summary.'


@pytest.mark.asyncio
@pytest.mark.parametrize('state,calls,reused', [
    ('idle', 100, True), ('idle', 101, False),
    ('asked', 900, True), ('needs_you', 900, True), ('open_pr', 900, True), ('background', 900, True),
])
async def test_a_long_thread_takes_only_its_own_unfinished_work(tmp_path, monkeypatch, state, calls, reused):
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
        result = await ctx.tool('project_send', session_id=ctx.sid, text='Use the blue fixture.')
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
                assert real(store, again) == row['admission_id']
                row = again
            return await manager.send(*args, row, authority.executing[ctx.parent], request)
        result = await ctx.turn(send_twice)
        assert result['new_thread'] and result['session_id'] != ctx.sid
        await ctx.settled(result['session_id'])
        assert len(texts(ctx, result['session_id'])) == 1
        assert len(texts(ctx, ctx.sid)) == 1, 'the reopened thread never gets the same words'


@pytest.mark.asyncio
async def test_a_running_turn_takes_a_correction_once_however_long_its_thread_is(tmp_path, monkeypatch):
    async with manager_with_thread(tmp_path, monkeypatch) as ctx:
        ctx.calls_made(ctx.sid, 900)
        authority, inner, release = ctx.env.authority, ctx.env.runner._handle_message, asyncio.Event()

        async def model(event):
            if event.source.chat_id == ctx.sid:
                await release.wait()
            return await inner(event)
        ctx.env.runner._handle_message = model
        steered, steer_agent = [], authority.steer_agent

        def steer(ref, generation, text, *args):
            steered.append((ref.session_id, text))
            return steer_agent(ref, generation, text, *args)
        monkeypatch.setattr(authority, 'steer_agent', steer)
        try:
            await rpc(ctx.env.viewer, 'prompt.submit', session_id=ctx.sid, input_id='mine', text='Keep going.')
            await async_wait_until(lambda: authority.executing.get(ctx.sid) is not None, what='the thread runs')
            one, again = await ctx.tool('project_send', repeat=2, session_id=ctx.sid, text='Use the blue fixture.')
        finally:
            release.set()
        assert one['status'] == 'queued' and one == again and 'new_thread' not in one
        assert steered == [(ctx.sid, 'Use the blue fixture.')]
        await ctx.settled(ctx.sid)
        assert {sid for sid, _ in ctx.received} == {ctx.sid}


@pytest.mark.asyncio
async def test_an_agents_message_hands_no_new_work_to_a_finished_thread(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, _), (second, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        with sessions.database(env.authority) as db, write_txn(db):
            project_board.update(db, project_board.get(db, env.pid, 'screen'), status='done')
        results, heard = [], []

        async def model(event):
            if event.source.chat_id == first:
                for purpose in ('', 'chore', *thread_reuse.NOT_WORK):
                    results.append(await message(first, bo, f'Words {purpose}', purpose=purpose))
            else:
                heard.append(event.text)
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: len(results) == 6, what='every message')
        refused, unknown, *kept = results
        assert not refused['success'] and 'needs a new thread' in refused['error']
        assert f'@session:{second}' in refused['error'] and 'purpose' in refused['error']
        assert not unknown['success']
        assert all(item['success'] for item in kept), kept
        await async_wait_until(lambda: all(f'Words {kind}' in ' '.join(heard) for kind in thread_reuse.NOT_WORK),
                               what='the notes arrive')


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
            one, again = await tool('home_steer', dict(session_id=sid, text='Now check the other one.'), 2)
            assert one.get('new_thread') and one['session_id'] == again['session_id'] != sid, one
            await async_wait_until(lambda: len(received) == 2, what='the new assignment runs')
            assert received[1][0] == one['session_id']
            assert 'Now check the other one.' in received[1][1] and f'@session:{sid}' in received[1][1]
        finally:
            await _stop(env.authority)
