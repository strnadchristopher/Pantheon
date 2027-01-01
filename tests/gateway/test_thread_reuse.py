"""New work from an agent lands in a new thread; a thread's own unfinished work, and the person, still reach the old one."""
import asyncio
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace

import pytest

from gateway import asks, project_board_sessions as sessions, session_home_dispatch as home
from gateway import session_project_manager_supervisor as supervisor
from gateway.session_ancillary import physical_target
from gateway.session_authority import SessionAuthority, admission_row
from gateway.session_contract import SessionRef
from gateway.session_results import execution_result
from hermes_cli import project_board
from hermes_cli.sqlite_util import write_txn
from persistence.conversation.usage import UsageDelta
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway, resolve, tool_call
from tests.gateway.test_shared_home import synthetic_owner  # a fixture
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')
OPEN_PR = json.dumps({'number': 7, 'repo': 'example/test', 'state': 'OPEN', 'detail': 'open, clean, checks: success'})


@asynccontextmanager
async def manager_with_thread(tmp_path, monkeypatch):
    """A manager that runs each tool call it is sent, and one thread it started, whose first turn has ended."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(supervisor, '_WINDOW', 3600)
        parent = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=parent, include_inventory=False)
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
        ctx.card(ctx.sid, status={'needs_you': 'needs_you', 'open_pr': 'pr_open'}.get(state, 'running'),
                 **({'pr': OPEN_PR} if state == 'open_pr' else {}))
        if state == 'asked':
            asks.create(ctx.env.store, session_id=ctx.sid, seq=1, kind='question', text='Which fixture?',
                        why='Two exist.', level='manager', project_id=ctx.env.pid)
        if state == 'background':
            ctx.env.authority.compute_owners = {ctx.sid}
        ctx.calls_made(ctx.sid, calls)
        result = await ctx.tool('project_send', session_id=ctx.sid, text='Use the blue fixture.')
        assert (result['session_id'] == ctx.sid) is reused, result
        assert ('new_thread' in result) is not reused
        await ctx.settled(result['session_id'])
        assert (texts(ctx, ctx.sid)[1:] == ['Use the blue fixture.']) is reused
