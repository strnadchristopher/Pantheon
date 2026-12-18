"""Project Manager through canonical RPC, owner FIFO and isolated profile stores."""
import asyncio
from contextlib import asynccontextmanager
from dataclasses import replace
import json
from types import SimpleNamespace

import pytest

from agent.agent_runtime_helpers import apply_pending_steer_to_tool_results
from agent.interrupt_control import InterruptControlMixin
from agent.model_metadata import estimate_messages_tokens_rough
from agent.turn_empty_response import REACTION_NO_REPLY_EXIT, recover_empty_response
from gateway import project_board_sessions as sessions
from gateway import session_home_dispatch as home
from gateway import session_project_manager as manager
from gateway import session_project_manager_supervisor as supervisor
from gateway import session_project_manager_tools as tools
from gateway.run import _build_gateway_agent_history
from gateway.session_coordinator_tools import reaction_scope
from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authority import SessionAuthority
from gateway.session_controls import AuthorityConnection
from gateway.session_home_threads import prepare_home_history
from gateway.session_local import create_local_session
from gateway.session_policy import policy_for_source
from gateway.session_results import execution_result
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from persistence.conversation.messages import TranscriptRead, TranscriptView
from persistence.core.errors import AuthorityRefusal
from persistence_assembly import close_stores_under
from session_rules.turns import HOME_HISTORY_DIGEST
from tests.fixtures.storage_read import conversation, transcript_rows
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_board_status import finish, start
from tests.gateway.test_shared_home import _local, _resume, synthetic_owner
from tests.waiting import async_wait_until
from tools.registry import registry
from tools.react_to_message_tool import check_react_requirements
from tools.schemas import get_tool_definitions

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


@asynccontextmanager
async def project_gateway(tmp_path, monkeypatch):
    schedule = SessionAuthority._schedule
    runner, authority, _, owner = await _local(tmp_path, monkeypatch)
    authority.profile_id = str(tmp_path)
    owner = replace(owner, profile_id=str(tmp_path), capabilities=_PURPOSE_CAPABILITIES['interactive'])
    for module in (manager, supervisor, tools):
        monkeypatch.setattr(module, 'host_owner_subject', lambda: owner.subject)
    # Tests control each observation without a wall-clock poll.
    monkeypatch.setattr(supervisor, 'start_supervisor', lambda authority: None)
    frames = []

    def write(frame):
        frames.append(frame)
        return True

    # The native desktop's bootstrap identity, so stored link lookups list the owner's sessions.
    viewer = AuthorityConnection(authority, SimpleNamespace(write=write), {
        'provider': 'local', 'user_id': owner.subject, 'profile_id': authority.profile_id,
        'instance_id': authority.instance_id, 'capabilities': owner.capabilities, 'native_bootstrap': True})
    folder = tmp_path / 'workspace'
    folder.mkdir()
    with projects_db.connect_closing(tmp_path / 'projects.db') as db:
        pid = projects_db.create_project(db, name='Sample project', primary_path=str(folder),
                                        instructions='Use the synthetic inputs.')
    try:
        yield SimpleNamespace(runner=runner, authority=authority, store=authority.persistence, viewer=viewer,
                              pid=pid, owner=owner, folder=folder, frames=frames, schedule=schedule)
    finally:
        tasks = [live.task for live in authority.sessions.values() if live.task and not live.task.done()]
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        await viewer.close()
        close_stores_under(tmp_path)


async def resolve(env):
    return await rpc(env.viewer, 'projects.manager.resolve', project_id=env.pid)


def tool_call(env, event, name=None, args=None):
    sid = event.source.chat_id
    ctx = SimpleNamespace(session_id=sid, enabled_toolsets=[], disabled_toolsets=[])
    owner = (env.authority, sid, env.authority.executing[sid])
    policy = policy_for_source(env.runner, event.source)
    with home.tool_scope(ctx, owner, policy), tools.tool_scope(ctx, owner, policy):
        names = {item['function']['name'] for item in get_tool_definitions(
            enabled_toolsets=ctx.enabled_toolsets, disabled_toolsets=ctx.disabled_toolsets, quiet_mode=True,
            skip_tool_search_assembly=True)}
        if name is None:
            assert not names.intersection({'project_thread', 'project_send', 'project_board', 'project_notes'})
            if event.turn_origin() == 'project_manager_update':
                assert ctx.disabled_toolsets == ['all']
            return
        assert name in names
        return json.loads(registry.dispatch(name, args, session_id=sid))


@pytest.mark.asyncio
async def test_manager_identity_is_owned_recoverable_and_excluded_from_the_board(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        first, second = await asyncio.gather(resolve(env), resolve(env))
        sid = first['session_id']
        assert second['session_id'] == sid and first['created'] != second['created']
        assert manager.is_project_manager(env.store, sid) == env.pid
        assert env.store.sessions.get(sid).cwd == str(env.folder)
        assert await rpc(env.viewer, 'projects.board.list', project_id=env.pid) == {'cards': []}
        marked, = (await rpc(env.viewer, 'session.list', scope='stored', query=sid, compact=True))['sessions']
        assert marked['project_manager'] == env.pid
        # The sidebar's live feed is where the client drops it from ordinary chats.
        live = (await rpc(env.viewer, 'session.list'))['sessions']
        assert {row['session_id']: row.get('project_manager') for row in live}[sid] == env.pid
        assert not any(row.get('project_manager') for row in live if row['session_id'] != sid)
        assert (await _resume(env.viewer, sid))['session_id'] != sid
        with pytest.raises(AuthorityRefusal, match='permission_denied'):
            await manager.resolve(env.authority, replace(env.owner, subject='another-person'), env.pid)
        with pytest.raises(AuthorityRefusal, match='profile_mismatch'):
            await manager.resolve(env.authority, replace(env.owner, profile_id='another-profile'), env.pid)
        from gateway.session_mutations import retire_live_sessions
        retire_live_sessions(env.authority, [sid])
        assert await resolve(env) == {'session_id': sid, 'created': False}


@pytest.mark.asyncio
async def test_manager_launches_one_thread_steers_and_forwards_an_answer(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        parent = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=parent, include_inventory=False)
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        release = asyncio.Event()
        started = asyncio.Event()
        launches, sends, received = [], [], []
        question = 'Which fixture should I use?'

        class ThreadAgent(InterruptControlMixin):
            _execution_thread_id = None

        async def model(event):
            sid = event.source.chat_id
            if sid == parent:
                if event.text == 'Start the work':
                    await asyncio.to_thread(tool_call, env, event, 'project_notes',
                                            {'action': 'write', 'text': 'Use one thread at a time.'})
                    for title in ('Check fixtures', 'Same work again'):
                        launches.append(await asyncio.to_thread(
                            tool_call, env, event, 'project_thread', {'title': title, 'brief': 'Inspect the fixture.'}))
                else:
                    sends.append(await asyncio.to_thread(tool_call, env, event, 'project_send',
                                                         {'session_id': launches[0]['session_ref'], 'text': event.text}))
                return 'Sent.'
            await asyncio.to_thread(tool_call, env, event)
            received.append(event.text)
            if len(received) == 1:
                assert 'Use the synthetic inputs.' in event.text
                assert 'Use one thread at a time.' in event.text
                worker = ThreadAgent()
                env.authority.adopt_agent(sid, env.authority.executing[sid], worker)
                started.set()
                await release.wait()
                results = [{'role': 'tool', 'content': 'Fixture listed.'}]
                apply_pending_steer_to_tool_results(worker, results, 1)
                assert results[-1]['role'] == 'user' and 'Check the newest fixture first' in results[-1]['content']
                response = question
            else:
                await asyncio.to_thread(sessions.complete_from_agent, env.authority, sid)
                response = 'Fixture checked.'
            seed_messages(env.store, sid, {'role': 'user', 'content': event.text},
                          {'role': 'assistant', 'content': response})
            execution_result.get()['result'] = {'final_response': response, 'failed': False}
            return response

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='launch', text='Start the work')
        await asyncio.wait_for(started.wait(), timeout=10)
        await async_wait_until(lambda: len(launches) == 2, what='both tool receipts')
        assert launches[0]['session_ref'] == launches[1]['session_ref']
        card, = (await rpc(env.viewer, 'projects.board.list', project_id=env.pid))['cards']
        sid = card['session_id']
        assert (card['title'], card['status'], sid) == ('Check fixtures', 'running', launches[0]['session_id'])
        with monkeypatch.context() as waiting:
            waiting.setattr(env.authority.sessions[sid].controls, 'first_waiting',
                            lambda generation: {'kind': 'approval', 'command': 'test fixture'})
            await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='prompt', text='Approve the fixture')
            await async_wait_until(lambda: len(sends) == 1, what='structured prompt refused')
            assert 'inside the thread' in sends.pop()['error']
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='steer', text='Check the newest fixture first')
        await async_wait_until(lambda: len(sends) == 1, what='steer accepted')
        assert sends[0]['status'] == 'queued'
        release.set()
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='thread question settled')
        card, = (await rpc(env.viewer, 'projects.board.list', project_id=env.pid))['cards']
        assert (card['status'], card['detail']) == ('needs_you', question)
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='answer', text='Use the blue fixture.')
        await async_wait_until(lambda: len(received) == 2, what='answer submitted to the thread')
        assert received[1] == 'Use the blue fixture.'
        await async_wait_until(lambda: len(sends) == 2, what='answer receipt')
        assert sends[1]['session_id'] == sid


@pytest.mark.asyncio
async def test_coordinator_can_react_with_the_opt_in_off_and_the_turn_ends_quietly(tmp_path, monkeypatch):
    from gateway.response_filters import is_intentional_silence_agent_result
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = (await resolve(env))['session_id']
        monkeypatch.setattr('tools.desktop_ui.user_enabled', lambda *args, **kwargs: False)
        assert not check_react_requirements()
        live = env.authority.sessions[sid]
        ctx = SimpleNamespace(enabled_toolsets=['desktop_ui'])
        with reaction_scope(ctx, (env.authority, sid, 1), policy_for_source(env.runner, live.source)):
            names = {tool['function']['name'] for tool in get_tool_definitions(
                enabled_toolsets=ctx.enabled_toolsets, quiet_mode=True, skip_tool_search_assembly=True)}
            assert 'react_to_message' in names
        assert 'react_to_message' not in {tool['function']['name'] for tool in get_tool_definitions(
            enabled_toolsets=ctx.enabled_toolsets, quiet_mode=True, skip_tool_search_assembly=True)}

        fake_result = json.dumps({'success': True, 'reactions': [{'author': 'agent', 'emoji': '👍'}]})
        messages = [{'role': 'user', 'content': 'Thanks.'},
                    {'role': 'tool', 'tool_name': 'react_to_message', 'content': fake_result}]
        agent = SimpleNamespace(_build_assistant_message=lambda *args: {'role': 'assistant'},
                                _has_content_after_think_block=bool)
        verdict = recover_empty_response(agent, SimpleNamespace(content=''), None, 'stop', final_response='',
                                         messages=messages, api_messages=[], conversation_history=[],
                                         active_system_prompt='', api_call_count=2, turn_exit_reason=None,
                                         preflight_compression_blocked=False)
        assert (verdict.action, verdict.final_response, verdict.api_call_count) == ('break', '', 2)
        assert verdict.turn_exit_reason == REACTION_NO_REPLY_EXIT
        result = {'turn_exit_reason': verdict.turn_exit_reason}
        assert is_intentional_silence_agent_result(result, '')
        assert env.runner._silence_allowed_for_source(live.source, None, True, result)


@pytest.mark.asyncio
async def test_supervisor_notes_external_threads_once_and_batches_question_and_finish(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(supervisor, '_WINDOW', 3600)
        parent = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=parent, include_inventory=False)
        question = 'Should the report include Appendix B?'
        work = []
        for cid in ('report', 'fixtures'):
            child = create_local_session(env.authority, env.owner,
                                         dict(source='gui', model='fixture', request_id=cid))
            await rpc(env.viewer, 'projects.board.save', project_id=env.pid, id=cid, body=cid.capitalize())
            with sessions.database(env.authority) as db, write_txn(db):
                project_board.update(db, project_board.get(db, env.pid, cid),
                                     session_id=child.session_id, status='running')
            work.append((child.session_id, start({'authority': env.authority}, child.session_id, 'Work on ' + cid)))
        await supervisor._observe(env.authority)
        assert any(frame.get('params', {}).get('payload', {}).get('threads_changed') for frame in env.frames)
        seed_messages(env.store, work[0][0], {'role': 'user', 'content': 'Write the report.'},
                      {'role': 'assistant', 'content': question})
        finish({'authority': env.authority}, work[0][1], question)
        sessions.complete_from_agent(env.authority, work[1][0])
        finish({'authority': env.authority}, work[1][1], 'Checked the fixtures.')
        await supervisor._observe(env.authority)
        queued = env.store.admissions.list(session_id=parent)
        assert len(queued) == 4  # two starts and two outcomes, all token-free
        monkeypatch.setattr(supervisor, '_WINDOW', 0)
        await supervisor._observe(env.authority)
        # Recreate the observer's in-memory state as on boot. Its durable facts still deduplicate.
        env.authority.__dict__.pop('_project_manager_board_views')
        await supervisor._observe(env.authority)
        assert len(env.store.admissions.list(session_id=parent)) == 5

        observed = []

        async def model(event):
            await asyncio.to_thread(tool_call, env, event)
            assert event.turn_origin() == 'project_manager_update'
            observed.extend(json.loads(event.text.split('\n\n', 1)[1]))
            return 'The fixtures are checked. Should the report include Appendix B?'

        env.runner._handle_message = model
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        from gateway.session_contract import SessionRef
        env.authority._schedule(SessionRef(env.authority.profile_id, parent))
        await async_wait_until(lambda: not env.store.admissions.list(session_id=parent), what='notes and update settled')
        assert [(fact['phase'], fact.get('question')) for fact in observed] == [('blocked', question), ('finished', None)]
        notes = [row['display_metadata']['home_task'] for row in transcript_rows(env.store, parent)
                 if 'home_task' in (row.get('display_metadata') or {})]
        assert [(task['phase'], task.get('question')) for task in notes] == [
            ('started', None), ('started', None), ('blocked', question), ('finished', None)]


@pytest.mark.asyncio
async def test_size_rollover_keeps_original_transcript_and_bounds_replay(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        parent = (await resolve(env))['session_id']
        old_text = 'Important original decision. ' + ('archive detail ' * 90)
        for offset in range(0, 300, 50):
            rows = [row for i in range(offset, offset + 50)
                    for row in ({'role': 'user', 'content': f'Request {i}. {old_text}'},
                                {'role': 'assistant', 'content': f'Completed step {i}. {old_text}'})]
            seed_messages(env.store, parent, *rows)
        for i in range(200):
            env.store.messages.append_completion_note(
                parent, f'note-{i}', 'Full thread reply ' * 500, 'text',
                {'completion_note': [f'["project-manager-note","route","{i}"]'],
                 'home_task': {'card': 'fixture', 'session': 'thread', 'title': 'T' * 10000,
                               'phase': 'blocked', 'question': 'Q' * 10000}}, role='assistant')
        entry = SimpleNamespace(session_id=parent, session_key=env.authority.sessions[parent].route)
        original = conversation(env.store, parent)
        replay = await prepare_home_history(env.runner, entry, original, {'sessions': {
            'home_thread_idle_seconds': 0, 'home_thread_daily_hour': -1, 'coordinator_history_tokens': 24000}})
        assert [row['display_kind'] for row in replay] == [HOME_HISTORY_DIGEST]
        model_messages, _ = _build_gateway_agent_history(replay)
        assert estimate_messages_tokens_rough(model_messages) <= 24000
        assert 'Completed step 299' in replay[0]['api_content']
        assert 'Full thread reply' not in replay[0]['api_content']
        assert len(transcript_rows(env.store, parent, TranscriptRead(view=TranscriptView.DISPLAY))) == len(original)


def test_hostile_board_fields_and_notes_have_hard_caps():
    cards = [{'id': str(i), 'status': 'running', 'title': 'x' * 12000, 'detail': 'x' * 12000,
              'activity': 'x' * 12000} for i in range(50)]
    snapshot = manager.board_snapshot(cards)
    assert 0 < len(snapshot) <= 40 and len(json.dumps(snapshot, ensure_ascii=False)) <= 6000
    assert all(len(card['activity']) <= 120 and len(card['detail']) <= 160 for card in snapshot)
    task = {'phase': 'blocked', 'title': 'x' * 12000, 'question': '\nq' * 12000}
    line = supervisor.note_line(task)
    assert len(line) <= 374 and '\n' not in line
    done = [dict(id=str(i), title='x', status='done', moved_at=i) for i in range(50)]
    snapshot = manager.board_snapshot(done)
    assert [int(card['card']) for card in snapshot] == list(range(49, 9, -1))
