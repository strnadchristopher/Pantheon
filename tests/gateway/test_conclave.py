"""Home's second view: agent traffic reads as Conclave, the person's exchange as the main chat, one session under both."""
import asyncio

import pytest

from agent.tool_dispatch_helpers import make_tool_result_message
from gateway.agent_identity import main_agent_name
from gateway.conclave import NOTICE_HEADER, turn_display
from gateway.response_filters import display_kind_for_event, persisted_user_metadata_for_event
from gateway.session_agent_message import _wake_main, stamp, submission_text
from gateway.session_display import restore_display
from gateway.session_restart_resume import _continuation_payload
from session_rules.turns import _INFLIGHT_TASK_REPLAY_HEADER, _SUMMARY_END_MARKER, SUMMARY_PREFIX
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_agent_message import agent_thread, finish, message, use_owner
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_prompt_queued_transfer import BufferedAgent
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def said(rows):
    return [row.get('text') or row.get('content') for row in rows if row['role'] in ('user', 'assistant')]


async def view(env, sid, name, **params):
    return await rpc(env.viewer, 'session.transcript', session_id=sid, view=name, **params)


def starts(env, sid):
    events = [frame['params'] for frame in env.frames if frame.get('method') == 'event']
    return [event['payload'] for event in events if event['type'] == 'message.start' and event['session_id'] == sid]


def storing_model(env, act):
    """A model whose turns store what the real agent stores: the input row as bound, then the reply."""
    async def model(event):
        sid = event.source.chat_id
        seed_messages(env.store, sid, {
            'role': 'user', 'content': event.text, 'display_kind': display_kind_for_event(event),
            'display_metadata': persisted_user_metadata_for_event(event)})
        await act(sid, event)
        seed_messages(env.store, sid, {'role': 'assistant', 'content': f'Reply to: {event.text[-12:].strip()}'})
        return finish()
    return model


@pytest.mark.asyncio
async def test_agent_traffic_and_the_persons_chat_read_as_two_views_of_one_session(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        thread, ada = agent_thread(env, 'voice')
        env.store.sessions.set_title(thread, 'Voice picker')

        async def act(sid, event):
            if sid == thread:
                assert (await message(sid, main_agent_name(env.store), 'Port is ready'))['success']

        env.runner._handle_message = storing_model(env, act)
        await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='a', text='What is for lunch')
        await rpc(env.viewer, 'prompt.submit', session_id=thread, input_id='b', text='Tell the main agent')
        await async_wait_until(lambda: len(starts(env, home)) == 2, what='the agent message reached Home')
        await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='c', text='Note to agents', audience='conclave')
        await async_wait_until(lambda: len(starts(env, home)) == 3 and not env.store.admissions.list(session_id=home),
                               what='settled')

        main, conclave = await view(env, home, 'main'), await view(env, home, 'conclave')
        assert said(main['rows']) == ['What is for lunch', 'Reply to: is for lunch']
        assert len(said(conclave['rows'])) == 4
        assert {row['audience'] for row in conclave['rows']} == {'conclave'}
        asked, reply, own, answer = conclave['rows']
        assert asked['header'] == {'role': 'thread', 'agent_name': ada, 'project': 'Sample project',
                                   'thread_title': 'Voice picker', 'session_id': thread}
        speaker = {'role': 'main', 'agent_name': main_agent_name(env.store), 'session_id': home}
        assert reply['header'] == answer['header'] == speaker
        assert (own['text'], own.get('header')) == ('Note to agents', None), 'the person wrote this one'

        first, agent, person = starts(env, home)
        assert 'audience' not in first
        assert (agent['audience'], agent['header']['session_id']) == ('conclave', thread)
        assert (person['audience'], person.get('header')) == ('conclave', None)
        # An older client reads everything, as before.
        every = await rpc(env.viewer, 'session.transcript', session_id=home)
        assert len(said(every['rows'])) == 6
        # Either view may leave reasoning out; a row reads back by its id alone.
        seed_messages(env.store, home, {'role': 'assistant', 'content': 'Noted', 'reasoning': 'Agents only'})
        lazy = (await view(env, home, 'conclave', reasoning='omit'))['rows'][-1]
        assert lazy['has_reasoning'] and 'reasoning' not in lazy
        read = await rpc(env.viewer, 'session.reasoning', session_id=home, row_id=lazy['row_id'])
        assert read['reasoning'] == 'Agents only'


@pytest.mark.asyncio
async def test_a_prompt_not_stored_yet_says_which_view_it_was_typed_in(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        home, release = (await _resume(env.viewer))['session_id'], asyncio.Event()

        async def model(event):
            await release.wait()
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='a', text='Note to agents', audience='conclave')
        await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='b', text='What is for lunch')
        pending = (await _resume(env.viewer))['pending']
        release.set()
        assert {row['input_id']: row['audience'] for row in pending} == {'a': 'conclave', 'b': 'main'}


@pytest.mark.asyncio
@pytest.mark.parametrize('running, sent, joins', [('conclave', 'main', True), ('main', 'conclave', False)])
async def test_a_main_chat_message_takes_over_a_conclave_turn_and_never_the_reverse(tmp_path, monkeypatch, running, sent, joins):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home, claimed, release = (await _resume(env.viewer))['session_id'], asyncio.Event(), asyncio.Event()
        agent = BufferedAgent()

        async def act(sid, event):
            if not event.text.endswith('opening'):
                return
            env.authority.adopt_agent(sid, env.authority.executing[sid], agent)
            claimed.set()
            await release.wait()
            if text := agent._drain_pending_steer():
                joined, = [row for row in env.store.admissions.list(session_id=sid, pending_only=False) if row.request_id == 'b']
                seed_messages(env.store, sid, {'role': 'user', 'content': text, 'display_metadata': {
                    'steer_admissions': [joined.admission_id], 'steer_submissions': ['b']}})

        env.runner._handle_message = storing_model(env, act)
        await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='a', text='opening', audience=running)
        await asyncio.wait_for(claimed.wait(), 30)
        receipt = await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='b', text='from him', audience=sent)
        assert receipt['status'] == ('started' if joins else 'queued')
        # What tells every other device to move the turn to the main chat.
        shown = [(row['audience'], row['steering']) for frame in env.frames if frame.get('method') == 'event'
                 for row in (frame['params'].get('payload') or {}).get('pending') or () if row['input_id'] == 'b']
        assert shown[-1] == (sent, joins), shown
        release.set()
        await async_wait_until(lambda: not env.store.admissions.list(session_id=home), what='settled')
        views = {name: said((await view(env, home, name))['rows']) for name in ('main', 'conclave')}
        assert views[running] == (['opening'] if joins else ['opening', 'Reply to: opening'])
        assert views[sent] == ['from him', 'Reply to: opening' if joins else 'Reply to: from him']
        assert len(starts(env, home)) == (1 if joins else 2)


@pytest.mark.asyncio
async def test_stored_rows_are_placed_by_kind_and_each_view_pages_whole(tmp_path, monkeypatch):
    """Rows from before Conclave: nothing is rewritten, and no row is in both views or neither."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        thread, ada = agent_thread(env, 'voice')
        sender = {'agent_name': ada, 'session_id': thread, 'role': 'thread', 'project': 'Sample project'}
        note = {'project': env.pid, 'name': 'Sample project', 'manager_session': 'pm', 'session': thread,
                'title': 'Voice', 'agent_name': ada}
        rows = [
            {'role': 'user', 'content': 'person 0'}, {'role': 'assistant', 'content': 'answer 0'},
            {'role': 'user', 'content': 'agent 1', 'display_kind': 'agent_message',
             'display_metadata': {'agent_message': sender}},
            {'role': 'assistant', 'content': 'to agent 1'},
            {'role': 'assistant', 'content': 'thread finished', 'display_metadata': {
                'completion_note': ['n1'], 'home_project': {**note, 'kind': 'finished', 'line': 'x'}}},
            {'role': 'assistant', 'content': 'thread asks you', 'display_metadata': {
                'completion_note': ['n2'], 'home_project': {**note, 'kind': 'needs_you', 'line': 'x'}}},
            {'role': 'user', 'content': f'{NOTICE_HEADER} Messages are being held.]',
             'display_kind': 'internal_notification'},
            {'role': 'assistant', 'content': 'let them wait'},
            {'role': 'user', 'content': 'Reminder: tea', 'display_kind': 'internal_notification'},
            {'role': 'assistant', 'content': 'time for tea'},
            {'role': 'user', 'content': 'person 2'},
            {'role': 'assistant', 'content': None, 'tool_calls': [
                {'id': 'm', 'type': 'function', 'function': {'name': 'desktop_project', 'arguments': '{}'}}]},
            {**make_tool_result_message('desktop_project', '{"success": true}', 'm'),
             'display_metadata': {'agent_messages_sent': [sender]}},
            {'role': 'assistant', 'content': 'answer 2'},
        ]
        seed_messages(env.store, home, *rows)
        for index in range(30):  # a long agent stretch between two lines of the person's chat
            seed_messages(env.store, home,
                          {'role': 'user', 'content': f'agent more {index}', 'display_kind': 'agent_message',
                           'display_metadata': {'agent_message': sender}},
                          {'role': 'assistant', 'content': f'to agent more {index}'})
        seed_messages(env.store, home, {'role': 'user', 'content': 'person 3'})

        expected = ['person 0', 'answer 0', 'thread asks you', 'Reminder: tea', 'time for tea', 'person 2', 'answer 2', 'person 3']
        assert said((await view(env, home, 'main'))['rows']) == expected
        for order in ('latest', 'oldest'):
            for name in ('main', 'conclave'):
                got, cursor = [], None
                while True:
                    page = await view(env, home, name, order=order, limit=4, **({'cursor': cursor} if cursor else {}))
                    got = page['rows'] + got if order == 'latest' else got + page['rows']
                    cursor = page['next_cursor']
                    if not cursor or not page['rows']:
                        break
                    assert len(page['rows']) == 4 or got[0 if order == 'latest' else -1] == page['rows'][
                        0 if order == 'latest' else -1]
                whole = await view(env, home, name, limit=500)
                assert got == whole['rows'], (order, name)
        conclave = (await view(env, home, 'conclave', limit=500))['rows']
        sent = [row for row in conclave if row['role'] == 'tool']
        assert [item['agent_name'] for item in sent[0]['recipients']] == [ada]
        assert next(row for row in conclave if row.get('text') == 'thread finished')['header']['session_id'] == thread

        # A cursor belongs to its view.
        cursor = (await view(env, home, 'main', limit=1))['next_cursor']
        refused = await env.viewer.dispatch({'id': 9, 'method': 'session.transcript', 'params': {
            'session_id': home, 'view': 'conclave', 'cursor': cursor}})
        assert 'error' in refused


@pytest.mark.asyncio
async def test_a_request_restated_by_a_compaction_opens_its_own_turn(tmp_path, monkeypatch):
    """The compacted row lost its display fields: the person's request must not follow the agent turn before it."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']
        thread, ada = agent_thread(env, 'voice')
        sender = {'agent_name': ada, 'session_id': thread, 'hops': 1}
        as_read = stamp(sender, 'Port is open', "this project's manager")['cli_turn_v1']['api_text']

        def compacted(request=''):
            restated = f'\n\n{_INFLIGHT_TASK_REPLAY_HEADER}\n{request}' if request else ''
            return {'role': 'user', 'content': f'{SUMMARY_PREFIX}\nEarlier work.\n\n{_SUMMARY_END_MARKER}{restated}',
                    '_compressed_summary': True}

        notice = {'role': 'user', 'content': f'{NOTICE_HEADER} Held.]', 'display_kind': 'internal_notification'}
        seed_messages(env.store, home, notice, {'role': 'assistant', 'content': 'noted'},
                      compacted('How is it going'), {'role': 'assistant', 'content': 'going well'},
                      compacted(submission_text({'agent_name': ada}, 'Port is ready')),
                      {'role': 'assistant', 'content': 'to the agent'},
                      compacted('Is it raining'), {'role': 'assistant', 'content': 'it is dry'},
                      compacted(as_read), {'role': 'assistant', 'content': 'to the agent again'},
                      {'role': 'user', 'content': 'person'}, {'role': 'assistant', 'content': 'to the person'},
                      compacted(notice['content']), {'role': 'assistant', 'content': 'let them wait'},
                      compacted(), {'role': 'assistant', 'content': 'still about the notice'})
        main = (await view(env, home, 'main', limit=500))['rows']
        assert said(main) == ['How is it going', 'going well', 'Is it raining', 'it is dry', 'person', 'to the person']


@pytest.mark.asyncio
async def test_conclave_belongs_to_the_main_agent_only_and_survives_a_restart(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        await _resume(env.viewer)
        thread, _ = agent_thread(env, 'voice')
        for params in ({'session_id': thread, 'audience': 'conclave'}, {'session_id': thread, 'audience': 'both'}):
            refused = await env.viewer.dispatch({'id': 9, 'method': 'prompt.submit', 'params': {
                'input_id': 'x', 'text': 'hi', **params}})
            assert 'error' in refused
        for original in ({'text': 'hi', 'audience_v1': 'conclave'},
                         {'text': 'hi', 'agent_message_v1': {'session_id': thread}}):
            resumed = _continuation_payload({'payload': original, 'request_id': 'r', 'admission_id': 'a', 'seq': 1},
                                            {'admission_id': 'a', 'attempt': 1, 'text': 'hi'})
            shown = turn_display(resumed)
            assert shown == {'kind': 'hidden', 'audience': 'conclave'} == restore_display(shown)


@pytest.mark.asyncio
async def test_a_notice_about_held_agent_messages_is_a_conclave_turn(tmp_path, monkeypatch):
    """The gateway's own notice wakes the main agent, and neither it nor the answer reaches the person's chat."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        home = (await _resume(env.viewer))['session_id']

        async def act(sid, event):
            pass

        env.runner._handle_message = storing_model(env, act)
        await rpc(env.viewer, 'prompt.submit', session_id=home, input_id='a', text='What is for lunch')
        await async_wait_until(lambda: starts(env, home) and not env.store.admissions.list(session_id=home),
                               what='the first turn')
        assert await _wake_main(env.authority, f'{NOTICE_HEADER} Messages are being held.]', 'held:1')
        await async_wait_until(lambda: len(starts(env, home)) == 2 and not env.store.admissions.list(session_id=home),
                               what='the notice turn')
        assert starts(env, home)[-1]['audience'] == 'conclave'
        assert said((await view(env, home, 'main'))['rows']) == ['What is for lunch', 'Reply to: is for lunch']
        assert len(said((await view(env, home, 'conclave'))['rows'])) == 2
