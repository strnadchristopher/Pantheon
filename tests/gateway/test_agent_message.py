"""Threads, Project Managers and the main agent messaging each other through the real tool, owner FIFO and isolated stores."""
import asyncio
import json
from types import SimpleNamespace

import pytest

from gateway import project_board_sessions as sessions
from gateway import session_agent_message as messages, session_home_dispatch as dispatch
from agent.tool_dispatch_helpers import make_tool_result_message
from gateway.agent_identity import MESSAGING_NOTE, agent_name, assign_agent
from gateway.response_filters import display_kind_for_event, persisted_user_metadata_for_event
from gateway.session_authority import SessionAuthority
from gateway.session_cli_turn import cli_turn
from gateway.session_local import create_local_session
from gateway.session_operator import is_viewer_input
from gateway.run_turn_progress import _tool_complete_payload
from gateway.session_results import execution_result
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway.test_home_dispatch import _tool, rpc
from tests.gateway.test_project_manager import board_thread, project_gateway, resolve
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.waiting import async_wait_until
from tools import project_tools
from tui_gateway.server import _history_to_messages
from tui_gateway.user_echo import admission_user_echo

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def agent_thread(env, cid):
    sid = board_thread(env, cid)
    assign_agent(env.authority, sid)
    return sid, agent_name(env.authority, sid)


def use_owner(env, monkeypatch):
    monkeypatch.setattr(messages, 'host_owner_subject', lambda: env.owner.subject)
    monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
    # The tool finds its chat through the turn's workspace route, which these model stubs do not open.
    monkeypatch.setattr(project_tools, 'project_turn', lambda task_id: (env.authority, task_id))


async def message(sid, name, text):
    return json.loads(await asyncio.to_thread(
        project_tools._message_action, {'name': name, 'text': text}, sid))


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


@pytest.mark.asyncio
async def test_agents_cannot_keep_each_other_awake(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        (first, ada), (_, bo) = agent_thread(env, 'voice'), agent_thread(env, 'screen')
        results = []

        async def model(event):
            sid = event.source.chat_id
            results.append(await message(sid, bo if sid == first else ada, f'Again {len(results)}'))
            execution_result.get()['result'] = {'final_response': 'Done.', 'failed': False}
            return 'Done.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='go', text='Start')
        await async_wait_until(lambda: any(not item['success'] for item in results), what='the chain stopped')
        assert [item['success'] for item in results] == [True] * messages.MAX_HOPS + [False]
        assert 'without the user' in results[-1]['error']
        # The person speaking starts a fresh chain; the hourly limit still holds.
        monkeypatch.setattr(messages, 'HOURLY_LIMIT', 0)
        await rpc(env.viewer, 'prompt.submit', session_id=first, input_id='more', text='Go on')
        await async_wait_until(lambda: len(results) == messages.MAX_HOPS + 2, what='the next turn')
        assert 'this hour' in results[-1]['error']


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
            with write_txn(db):  # a finished thread still takes a message
                project_board.update(db, project_board.get(db, other, 'screen'), status='done')
        plan = {near: [chief, bo, far, other_chief], boss: [ada, other_chief, bo], home: [ada, boss, far]}
        sent, seen = {}, []

        async def model(event):
            sid = event.source.chat_id
            if event.text == 'Start':
                sent[sid] = [await message(sid, name, f'Hello {index}') for index, name in enumerate(plan[sid])]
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
