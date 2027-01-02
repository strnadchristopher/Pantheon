"""Project Manager through canonical RPC, owner FIFO and isolated profile stores."""
import asyncio
from contextlib import asynccontextmanager
from dataclasses import replace
import json
from types import SimpleNamespace

import pytest

from agent.turn_iteration_prep import _inject_pending_steer
from agent.interrupt_control import InterruptControlMixin
from agent.model_metadata import estimate_messages_tokens_rough
from agent.turn_empty_response import MACHINERY_NO_REPLY_ROW, REACTION_NO_REPLY_EXIT, recover_empty_response
from gateway import ask_flow
from gateway import project_board_sessions as sessions
from gateway import session_home_dispatch as home
from gateway import session_project_manager as manager
from gateway import session_project_manager_supervisor as supervisor
from gateway import session_project_manager_tools as tools
from gateway.run import _build_gateway_agent_history
from gateway.session_coordinator_tools import reaction_scope
from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authority import SessionAuthority
from gateway.session_contract import SessionRef
from gateway.session_controls import AuthorityConnection, _compact_list_row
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
from tests.gateway.thread_routing_fixtures import seed_thread_subscription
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
    for module in (manager, supervisor, tools, ask_flow):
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
                assert names == {'desktop_project'}
            return
        assert name in names
        return json.loads(registry.dispatch(name, args, session_id=sid))


def notices(env):
    """The supervisor's durable facts, one per note it decided to post."""
    with sessions.database(env.authority) as db:
        return [json.loads(row['facts']) for row in db.execute(
            'SELECT facts FROM project_manager_notices WHERE project_id=? ORDER BY rowid', (env.pid,))]


def task_notes(env, sid):
    return [row for row in transcript_rows(env.store, sid) if 'home_task' in (row.get('display_metadata') or {})]


# WIRE CONTRACT item 4: Home's task note shape plus the optional question and card.
NOTE_KEYS = {'session', 'title', 'phase', 'outcome', 'recap', 'pr', 'question', 'card'}


def board_thread(env, cid):
    """A thread the user started from the board, not through the manager."""
    child = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture', request_id=cid))
    with sessions.database(env.authority) as db:
        project_board.save(db, env.owner, env.pid, cid, None, cid.capitalize())
        with write_txn(db):
            project_board.update(db, project_board.get(db, env.pid, cid), session_id=child.session_id,
                                 status='running')
    return child.session_id


def update_turns(env, sid):
    return [row for row in env.store.admissions.list(session_id=sid)
            if row.request_id.startswith(f'["{manager.UPDATE_PRODUCER}",')]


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
        # No chat list carries it (G1): the live feed leaves it out instead of asking clients to.
        live = (await rpc(env.viewer, 'session.list'))['sessions']
        assert sid not in {row['session_id'] for row in live}
        assert (await _resume(env.viewer, sid))['session_id'] != sid
        with pytest.raises(AuthorityRefusal, match='permission_denied'):
            await manager.resolve(env.authority, replace(env.owner, subject='another-person'), env.pid)
        with pytest.raises(AuthorityRefusal, match='profile_mismatch'):
            await manager.resolve(env.authority, replace(env.owner, profile_id='another-profile'), env.pid)
        from gateway.session_mutations import retire_live_sessions
        retire_live_sessions(env.authority, [sid])
        assert await resolve(env) == {'session_id': sid, 'created': False, 'manager_name': first['manager_name']}


@pytest.mark.asyncio
async def test_manager_launches_one_thread_steers_and_forwards_an_answer(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(supervisor, '_WINDOW', 3600)  # notes only: this test drives no update turn
        parent = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=parent, include_inventory=False)
        seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        release = asyncio.Event()
        answered = asyncio.Event()
        started = asyncio.Event()
        launches, sends, received, handed = [], [], [], []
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
                elif question in event.text:
                    handed.append(event.text)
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
                _inject_pending_steer(worker, results, worker._drain_pending_steer())
                assert results[-1]['role'] == 'user' and 'Check the newest fixture first' in results[-1]['content']
                response = question
            else:
                await answered.wait()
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
        # The manager has the receipt and links the thread itself: no separate start note.
        await supervisor._observe(env.authority)
        assert notices(env) == []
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
        # The manager holds the question first, so the person is not asked and gets no note of it.
        assert (card['status'], card['detail']) == ('running', f'Asked its Project Manager: {question}')
        await supervisor._observe(env.authority)
        await supervisor._observe(env.authority)
        await async_wait_until(lambda: handed, what='question handed to the manager')
        assert len(handed) == 1 and notices(env) == []
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='answer', text='Use the blue fixture.')
        await async_wait_until(lambda: len(received) == 2, what='answer submitted to the thread')
        assert received[1] == 'Use the blue fixture.'
        await async_wait_until(lambda: len(sends) == 2, what='answer receipt')
        assert sends[1]['session_id'] == sid
        # The forwarded answer resumed the waiting thread: its card is Running again, with no start note.
        card, = (await rpc(env.viewer, 'projects.board.list', project_id=env.pid))['cards']
        assert card['status'] == 'running'
        await supervisor._observe(env.authority)
        assert notices(env) == [] and len(handed) == 1
        answered.set()
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='answered thread settled')
        await supervisor._observe(env.authority)
        assert [note['phase'] for note in notices(env)] == ['finished']


@pytest.mark.asyncio
async def test_agents_know_their_names_and_the_manager_knows_its_agents(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        resolved = await resolve(env)
        parent, boss = resolved['session_id'], resolved['manager_name']
        restore_config = seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        launches, heard, told = [], [], []

        def manager_guidance(event):
            ctx = SimpleNamespace(session_id=parent, enabled_toolsets=[], disabled_toolsets=[])
            owner = (env.authority, parent, env.authority.executing[parent])
            with tools.tool_scope(ctx, owner, policy_for_source(env.runner, event.source)):
                return tools.guidance(env.authority, parent, ctx)

        async def model(event):
            sid = event.source.chat_id
            if sid == parent and launches:
                told.append(await asyncio.to_thread(manager_guidance, event))
                return 'Greeted.'
            if sid == parent:
                launches.append(await asyncio.to_thread(tool_call, env, event, 'project_thread',
                                                        {'title': 'Red sidebar', 'brief': 'Make it red.'}))
                return 'Sent.'
            heard.append(sessions.project_guidance(env.authority, sid))
            execution_result.get()['result'] = {'final_response': 'Red.', 'failed': False}
            return 'Red.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='launch', text='Start the work')
        # The thread can run before the call that started it has returned.
        await async_wait_until(lambda: heard and launches, what='the thread ran and its launch returned')
        launch, = launches
        sid, agent = launch['session_id'], launch['agent_name']
        assert agent and agent != boss
        assert f'You are {agent},' in heard[0]
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='who', text='Who is on it?')
        await async_wait_until(lambda: told, what='the manager answered')
        assert f'You are {boss},' in told[0] and f'"agent": "{agent}"' in told[0]
        await rpc(env.viewer, 'session.mutate', session_id=sid, request_id='rename', operation='rename',
                  expected_revision=env.store.sessions.get(sid).runtime_revision, payload={'title': 'Crimson sidebar'})
        card, = (await rpc(env.viewer, 'projects.board.list', project_id=env.pid))['cards']
        assert (card['agent_name'], card['title']) == (agent, 'Crimson sidebar')
        rows = {row['session_id']: row for row in (await rpc(env.viewer, 'session.list'))['sessions']}
        assert (rows[sid]['agent_name'], rows[sid]['title']) == (agent, 'Crimson sidebar')
        # The sidebars and the phone ask for the slim row; it carries the name too.
        assert _compact_list_row(rows[sid])['agent_name'] == agent
        # A thread from before agents had names stays unnamed, and hears no name.
        restore_config()
        old = board_thread(env, 'legacy')
        assert 'You are' not in sessions.project_guidance(env.authority, old)


@pytest.mark.asyncio
async def test_a_finished_card_is_read_again_only_when_it_or_its_chat_changes(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = board_thread(env, 'settled')
        with sessions.database(env.authority) as db, write_txn(db):
            project_board.update(db, project_board.get(db, env.pid, 'settled'), status='done')
        reads, refresh = [], sessions.refresh

        def counted(authority, row, *args):
            reads.append(row['id'])
            return refresh(authority, row, *args)

        monkeypatch.setattr(sessions, 'refresh', counted)

        async def listed():
            reads.clear()
            card, = (await rpc(env.viewer, 'projects.board.list', project_id=env.pid))['cards']
            return card, len(reads)

        for _ in range(3):  # a first read may still settle the row
            await listed()
        card, count = await listed()
        assert (card['status'], count) == ('done', 0)
        env.store.sessions.set_title(sid, 'A new name')
        card, count = await listed()
        assert (card['title'], count) == ('A new name', 1)
        env.runner._handle_message = lambda event: asyncio.sleep(0, result='Again.')
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='again', text='Once more')
        assert (await listed())[1] == 1


@pytest.mark.asyncio
async def test_coordinator_can_react_with_the_opt_in_off_and_the_turn_ends_quietly(tmp_path, monkeypatch):
    from gateway.response_filters import is_intentional_silence_agent_result, is_intentional_silence_response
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

        def offered(session_id):
            scoped = SimpleNamespace(enabled_toolsets=['desktop_ui'])
            source = env.authority.sessions[session_id].source
            with reaction_scope(scoped, (env.authority, session_id, 1), policy_for_source(env.runner, source)):
                return 'react_to_message' in {tool['function']['name'] for tool in get_tool_definitions(
                    enabled_toolsets=scoped.enabled_toolsets, quiet_mode=True, skip_tool_search_assembly=True)}

        # Home (the Oracle) reacts without the opt-in too; an ordinary chat still needs it.
        home_sid = (await _resume(env.viewer))['session_id']
        chat = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture', request_id='chat'))
        assert (offered(home_sid), offered(chat.session_id)) == (True, False)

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
        # The turn is closed with the silent marker, which no client shows as a reply.
        assert (messages[-1]['role'], messages[-1]['content']) == ('assistant', MACHINERY_NO_REPLY_ROW)
        assert is_intentional_silence_response(MACHINERY_NO_REPLY_ROW)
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
        assert len(queued) == 4  # two starts and one result, token-free, and the question for the manager to settle
        monkeypatch.setattr(supervisor, '_WINDOW', 0)
        await supervisor._observe(env.authority)
        # Recreate the observer's in-memory state as on boot. Its durable facts still deduplicate.
        env.authority.__dict__.pop('_project_manager_board_views')
        await supervisor._observe(env.authority)
        assert len(env.store.admissions.list(session_id=parent)) == 5

        observed = []

        async def model(event):
            if question in event.text:
                return 'I will settle it.'
            await asyncio.to_thread(tool_call, env, event)
            assert event.turn_origin() == 'project_manager_update'
            observed.extend(json.loads(event.text.split('\n\n', 1)[1]))
            return 'The fixtures are checked.'

        env.runner._handle_message = model
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        from gateway.session_contract import SessionRef
        env.authority._schedule(SessionRef(env.authority.profile_id, parent))
        await async_wait_until(lambda: not env.store.admissions.list(session_id=parent), what='notes and update settled')
        assert [(fact['phase'], fact.get('question')) for fact in observed] == [('finished', None)]
        notes = [row['display_metadata']['home_task'] for row in transcript_rows(env.store, parent)
                 if 'home_task' in (row.get('display_metadata') or {})]
        assert [(task['phase'], task.get('question')) for task in notes] == [
            ('started', None), ('started', None), ('finished', None)]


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


@pytest.mark.asyncio
async def test_supervisor_posts_once_across_restart_folds_late_outcomes_and_reports_follow_ups(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(supervisor, '_WINDOW', 0)
        parent = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=parent, include_inventory=False)
        threads = [board_thread(env, cid) for cid in ('alpha', 'beta', 'gamma')]
        turns = [start({'authority': env.authority}, sid, 'Work on it') for sid in threads]
        await supervisor._observe(env.authority)
        assert [note['phase'] for note in notices(env)] == ['started'] * 3
        assert update_turns(env, parent) == []  # a start is a note only, never a model turn

        def settle(index, claimed, reply):
            sessions.complete_from_agent(env.authority, threads[index])
            finish({'authority': env.authority}, claimed, reply)

        settle(0, turns[0], 'Alpha done. Details follow.')
        settle(1, turns[1], 'Beta done. Details follow.')
        await supervisor._observe(env.authority)
        first, = update_turns(env, parent)
        # An outcome that lands while that update is pending is noted and waits for the next update.
        settle(2, turns[2], 'Gamma done. Details follow.')
        for _ in range(3):
            await supervisor._observe(env.authority)
        assert [row.admission_id for row in update_turns(env, parent)] == [first.admission_id]
        # A restart forgets the observer's views; the durable facts still post each note once.
        env.authority.__dict__.pop('_project_manager_board_views')
        await supervisor._observe(env.authority)
        assert [note['phase'] for note in notices(env)] == ['started'] * 3 + ['finished'] * 3
        assert [row.admission_id for row in update_turns(env, parent)] == [first.admission_id]

        observed = []

        async def model(event):
            await asyncio.to_thread(tool_call, env, event)
            assert event.turn_origin() == 'project_manager_update'
            observed.append([fact['title'] for fact in json.loads(event.text.split('\n\n', 1)[1])])
            return 'Update posted.'

        env.runner._handle_message = model
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        env.authority._schedule(SessionRef(env.authority.profile_id, parent))
        await async_wait_until(lambda: not env.store.admissions.list(session_id=parent), what='first update settled')
        await supervisor._observe(env.authority)
        await async_wait_until(lambda: len(observed) == 2 and not env.store.admissions.list(session_id=parent),
                               what='folded update settled')
        assert observed == [['Alpha', 'Beta'], ['Gamma']]

        # Follow-up work handed to the same thread reports its outcome again; its restart is not news.
        follow = start({'authority': env.authority}, threads[0], 'One more change')
        await supervisor._observe(env.authority)
        settle(0, follow, 'Alpha changed again. Details follow.')
        await supervisor._observe(env.authority)
        await async_wait_until(lambda: len(observed) == 3 and not env.store.admissions.list(session_id=parent),
                               what='follow-up update settled')
        assert observed[2] == ['Alpha']
        assert [note['phase'] for note in notices(env)] == ['started'] * 3 + ['finished'] * 4
        rows = task_notes(env, parent)
        assert len(rows) == 7 and {row['role'] for row in rows} == {'assistant'}
        for row in rows:
            task = row['display_metadata']['home_task']
            assert set(task) <= NOTE_KEYS and task['card'] in {'alpha', 'beta', 'gamma'}
            assert task['session'] == threads[['alpha', 'beta', 'gamma'].index(task['card'])]


@pytest.mark.asyncio
async def test_notes_keep_homes_task_shape(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        await resolve(env)
        sid = board_thread(env, 'alpha')
        url = 'https://github.com/acme/app/pull/7'
        card = {'id': 'alpha', 'session_id': sid, 'title': 'Alpha', 'status': 'pr_open', 'detail': None,
                'pr': {'number': 7, 'repo': 'acme/app', 'url': url, 'base': 'main', 'head_sha': 'a' * 40,
                       'mergeable': True, 'detail': ''}}

        def transition(**changes):
            (facts, announce, _), = supervisor._card_transitions(env.authority, {'attempt': None},
                                                                 dict(card, **changes))
            assert announce and set(facts) <= NOTE_KEYS
            return facts

        # A pull request travels as its URL, as Home's notes carry it.
        assert transition()['pr'] == url
        failed = start({'authority': env.authority}, sid, 'Work')
        finish({'authority': env.authority}, failed, 'Tests failed. The build broke.', outcome='failed')
        assert transition()['pr'] == url
        # A failure is an outcome; a thread waiting on the person is blocked, with no outcome.
        facts = transition(status='needs_you', pr=None, detail='Tests failed.')
        assert (facts['phase'], facts['outcome']) == ('finished', 'attention')
        waiting = start({'authority': env.authority}, sid, 'Try again')
        seed_messages(env.store, sid, {'role': 'user', 'content': 'Try again'},
                      {'role': 'assistant', 'content': 'Build fixed.\nWhich branch should I push?'})
        finish({'authority': env.authority}, waiting, 'Build fixed.\nWhich branch should I push?')
        facts = transition(status='needs_you', pr=None, detail='Which branch should I push?')
        assert (facts['phase'], facts['question']) == ('blocked', 'Which branch should I push?')
        assert 'outcome' not in facts
        assert transition(status='done')['pr'] == url


@pytest.mark.asyncio
async def test_manager_guidance_holds_its_caps_with_hostile_project_data(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        parent = (await resolve(env))['session_id']
        with sessions.database(env.authority) as db:
            with write_txn(db):
                db.execute('UPDATE projects SET name=?, instructions=? WHERE id=?', ('N' * 5000, 'I' * 5000, env.pid))
            with pytest.raises(AuthorityRefusal):
                project_board.project_notes(db, env.pid, 'P' * 5000)
            project_board.project_notes(db, env.pid, 'P' * 4000)
            for i in range(60):
                project_board.save(db, env.owner, env.pid, f'card-{i}', None, 'B' * 5000)
                with write_txn(db):
                    project_board.update(db, project_board.get(db, env.pid, f'card-{i}'), title='T' * 5000,
                                         detail='D\n' * 2500, status='needs_you')
        monkeypatch.setattr(tools, 'turn_tools', lambda agent: {'project_thread'})  # as inside the manager's tool turn
        text = await asyncio.to_thread(tools.guidance, env.authority, parent)
        head, data = text.split('Live board data: ')
        snapshot = json.loads(data)
        assert 0 < len(snapshot) <= 40 and len(data) <= 6000
        assert all(len(card['title']) <= 80 and len(card.get('detail', '')) <= 160 for card in snapshot)
        assert 'I' * 2000 in head and 'I' * 2001 not in head
        assert 'P' * 4000 in head and 'N' * 200 in head and 'N' * 201 not in head
        assert len(text) <= len(tools._GUIDANCE) + 200 + 1000 + 2000 + 4000 + 6000 + 300


@pytest.mark.asyncio
async def test_manager_sends_the_full_board_once_per_context_then_only_changes(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        parent = (await resolve(env))['session_id']
        with sessions.database(env.authority) as db:
            project_board.project_notes(db, env.pid, 'Prefer small PRs.')
            for i in range(30):
                project_board.save(db, env.owner, env.pid, f'card-{i}', None, f'Work item {i}. ' * 20)
        monkeypatch.setattr(tools, 'turn_tools', lambda agent: {'project_thread'})  # as inside the manager's tool turn

        async def turn(text):
            # The turn's guidance rides its user message, which the next turn replays.
            note = await asyncio.to_thread(tools.guidance, env.authority, parent)
            seed_messages(env.store, parent, {'role': 'user', 'content': text, 'api_content': f'{text}\n\n{note}'},
                          {'role': 'assistant', 'content': 'Noted.'})
            return note

        first = await turn('What is on the board?')
        assert 'Prefer small PRs.' in first and len(json.loads(first.split('Live board data: ')[1])) == 30
        quiet = await turn('Anything new?')
        assert 'Prefer small PRs.' not in quiet and 'card-' not in quiet
        assert len(quiet) * 10 < len(first)

        with sessions.database(env.authority) as db:
            with write_txn(db):
                project_board.update(db, project_board.get(db, env.pid, 'card-7'), status='needs_you',
                                     detail='Which branch?')
            project_board.project_notes(db, env.pid, 'Prefer small PRs. Ship on Fridays.')
        changed = await turn('And now?')
        delta = json.loads(changed.split('unchanged; project_board list returns the whole board): ')[1])
        assert [card['card'] for card in delta['changed']] == ['card-7'] and delta['changed'][0]['detail'] == 'Which branch?'
        # Changed notes resend the guidance in full; the board stays a delta against the one full copy.
        assert 'Ship on Fridays.' in changed and len(changed) * 2 < len(first)

        # Once compaction archives the full copy, the next turn carries it again.
        env.store.messages.compact(parent, [])
        assert len(json.loads((await turn('Fresh start.')).split('Live board data: ')[1])) == 30


@pytest.mark.asyncio
async def test_replayed_notes_are_one_line_and_home_keeps_its_rollover_rules(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        parent = (await resolve(env))['session_id']
        seed_messages(env.store, parent, {'role': 'user', 'content': 'Start the report.'},
                      {'role': 'assistant', 'content': 'Started a thread.'})
        for i in range(3):
            env.store.messages.append_completion_note(
                parent, f'note-{i}', 'Full thread reply\n' * 500, 'text',
                {'completion_note': [f'["{manager.NOTE_PRODUCER}","route","{i}"]'],
                 'home_task': {'card': 'report', 'session': 'thread', 'title': 'Report\n' * 100,
                               'phase': 'finished', 'recap': 'Report written. ' * 100}}, role='assistant')
        roomy = {'sessions': {'home_thread_idle_seconds': 0, 'home_thread_daily_hour': -1,
                              'coordinator_history_tokens': 10 ** 9}}
        entry = SimpleNamespace(session_id=parent, session_key=env.authority.sessions[parent].route)
        replay = await prepare_home_history(env.runner, entry, conversation(env.store, parent), roomy)
        notes = [row for row in replay if 'home_task' in (row.get('display_metadata') or {})]
        assert len(notes) == 3 and HOME_HISTORY_DIGEST not in {row.get('display_kind') for row in replay}
        for row in notes:
            assert row['content'] == row['api_content'] and len(row['content']) <= 374 and '\n' not in row['content']
        model_messages, _ = _build_gateway_agent_history(replay)
        assert 'Full thread reply' not in json.dumps(model_messages)

        # Oracle (Home) is a long-lived coordinator too: the size budget applies to it. With the budget
        # off, its idle and daily rules alone decide, and a busy conversation keeps its context.
        home = (await _resume(env.viewer))['session_id']
        seed_messages(env.store, home, *[row for i in range(200) for row in (
            {'role': 'user', 'content': f'Question {i}. ' + 'detail ' * 60},
            {'role': 'assistant', 'content': f'Answer {i}. ' + 'detail ' * 60})])
        history = conversation(env.store, home)
        home_entry = SimpleNamespace(session_id=home, session_key=env.authority.sessions[home].route)
        off = {'sessions': {'home_thread_idle_seconds': 0, 'home_thread_daily_hour': -1,
                            'coordinator_history_tokens': 0}}
        assert await prepare_home_history(env.runner, home_entry, history, off) == history
        assert HOME_HISTORY_DIGEST not in {row.get('display_kind') for row in conversation(env.store, home)}
        tight = {'sessions': {'home_thread_idle_seconds': 0, 'home_thread_daily_hour': -1,
                              'coordinator_history_tokens': 4000}}
        rolled = await prepare_home_history(env.runner, home_entry, history, tight)
        assert [row['display_kind'] for row in rolled] == [HOME_HISTORY_DIGEST]
        assert 'Question 199.' in rolled[0]['api_content']


@pytest.mark.asyncio
async def test_manager_is_never_a_chat_in_any_listing(tmp_path, monkeypatch):
    """G1: a Project Manager is opened from its project. Every chat list leaves it out, whatever the
    client asks for (hidden rows, a title search, the live feed, the active list); only an exact-ID
    lookup (a session link) still resolves it, marked as the project's manager."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = (await resolve(env))['session_id']
        seed_messages(env.store, sid, {'role': 'user', 'content': 'How is the project going?'},
                      {'role': 'assistant', 'content': 'Two cards are running.'})
        chat = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture', request_id='c'))
        seed_messages(env.store, chat.session_id, {'role': 'user', 'content': 'An ordinary chat'})

        def ids(result):
            return {row.get('session_id') or row.get('id') for row in result['sessions']}

        for params in ({'scope': 'stored', 'picker': True, 'chats_only': True, 'compact': True},
                       {'scope': 'stored', 'picker': True, 'chats_only': True, 'include_hidden': True},
                       {'scope': 'stored', 'query': 'Project Manager'},
                       {'scope': 'stored', 'query': 'How is the project'},
                       {'scope': 'stored', 'query': sid, 'picker': True, 'compact': True},
                       {'scope': 'stored', 'query': sid, 'chats_only': True, 'include_hidden': True},
                       {}, {'include_hidden': True}):
            listed = ids(await rpc(env.viewer, 'session.list', **params))
            assert sid not in listed, params
        assert chat.session_id in ids(await rpc(env.viewer, 'session.list', scope='stored', picker=True,
                                                chats_only=True))
        assert sid not in ids(await rpc(env.viewer, 'session.active_list'))
        marked, = (await rpc(env.viewer, 'session.list', scope='stored', query=sid))['sessions']
        assert marked['project_manager'] == env.pid
        assert env.store.sessions.get(sid).hidden


@pytest.mark.asyncio
async def test_a_manager_made_visible_before_the_fix_is_hidden_again_on_resolve(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = (await resolve(env))['session_id']
        env.store.sessions.set_hidden(sid, False)
        env.store.sessions.set_pinned(sid, True)
        assert (await resolve(env))['session_id'] == sid
        assert env.store.sessions.get(sid).hidden
