"""A Project Manager's history cutover: what the fresh context starts with, and that nothing else moves."""
import asyncio
import json
import os
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest

from agent.tool_call_batches import expand_local_tool_batches
from agent.tool_dispatch_helpers import make_tool_result_message
from agent.transports.types import ToolCall
from gateway import agent_outbox, asks
from gateway import session_manager_handoff as handoff
from gateway.response_filters import display_kind_for_event, persisted_user_metadata_for_event
from gateway.session_home_threads import prepare_home_history
from gateway.session_project_manager import managers
from persistence.conversation.messages import TranscriptRead, TranscriptView
from persistence_assembly import open_persistence, profile_scope
from session_rules.turns import HOME_HISTORY_DIGEST
from tests.fixtures.storage_read import conversation, transcript_rows
from tests.fixtures.storage_seed import seed_messages, seed_session
from tests.gateway.test_agent_message import admissions, agent_thread, finish, message, use_owner
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import board_thread, project_gateway, resolve
from tests.gateway.test_shared_home import synthetic_owner
from tests.waiting import async_wait_until
from tools.session_search_tool import session_search

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')

_TIGHT = {'home_thread_idle_seconds': 0, 'home_thread_daily_hour': -1, 'coordinator_history_tokens': 4000}


def _send(call_id, to, text, /, **result):
    arguments = {'calls': [{'name': 'desktop_project', 'arguments': {'action': 'message', 'name': to, 'text': text}}]}
    return ({'role': 'assistant', 'content': '', 'tool_calls': [{'id': call_id, 'type': 'function', 'function': {
                'name': 'tool_call', 'arguments': json.dumps(arguments)}}]},
            make_tool_result_message('desktop_project', json.dumps(result), call_id))


def _typed(text):
    return {'role': 'user', 'content': text, 'display_metadata': {'submission_id': 'sent-from-the-app'}}


def _agent(name, text, role='thread'):
    return {'role': 'user', 'display_kind': 'agent_message', 'content': f'From {name}, another project agent:\n\n{text}',
            'display_metadata': {'agent_message': {'agent_name': name, 'role': role, 'session_id': f'{name}-id'}}}


_CONVERSATION = (
    _typed('Keep the sidebar narrow.'),
    {'role': 'assistant', 'content': 'The sidebar stays narrow.'},
    {'role': 'user', 'display_kind': 'oracle_handoff', 'content': "From Noah, on the user's behalf:\n\nShip the sidebar by 2 PM."},
    *_send('sent', 'noah-id', 'ETA for the sidebar is 9:30 AM.', success=True, to='Noah', session_id='noah-id', status='queued'),
    *_send('refused', 'nobody', 'This one never left.', success=False, error='No such agent'),
    _agent('Ada', 'The sidebar branch is ready.'),
    {'role': 'assistant', 'content': 'Noted.'},
    # A copy that compaction restated: a plain user row, without its sender.
    {'role': 'user', 'content': 'From Bea, another project agent:\n\nThe tests pass.'},
    {'role': 'user', 'display_kind': 'hidden', 'content': 'Internal instructions.'},
    {'role': 'assistant', 'content': 'Internal narration.'},
)
_BULK = ({'role': 'user', 'display_kind': 'internal_notification', 'content': 'tick'},
         *({'role': 'assistant', 'content': f'PRIVATE {i} ' * 2000} for i in range(3)))


async def _cut_over(env, sid, **settings):
    entry = SimpleNamespace(session_id=sid, session_key=env.authority.sessions[sid].route)
    replay = await prepare_home_history(env.runner, entry, conversation(env.store, sid), {'sessions': {**_TIGHT, **settings}})
    assert [row['display_kind'] for row in replay] == [HOME_HISTORY_DIGEST]
    return replay[0]['api_content']


def _saved(store):
    """Open asks, messages waiting for the manager, and the project binding."""
    return asks.listed(store), agent_outbox.entries(store), managers(store)


def _sections(text):
    """Heading -> its lines."""
    found, heading = {}, ''
    for line in text.splitlines()[1:]:
        if line.startswith('- '):
            found[heading].append(line)
        else:
            heading = line.partition(':')[0].partition(' (')[0]
            found[heading] = []
    return found


@pytest.mark.asyncio
async def test_fresh_context_keeps_asks_promises_and_real_senders_across_cutovers(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = (await resolve(env))['session_id']
        thread = board_thread(env, 'alpha')
        held = asks.create(env.store, session_id=thread, seq=1, kind='question', text='Which width?', why='Two fit.',
                           level='manager', project_id=env.pid)
        raised = asks.create(env.store, session_id=sid, seq=1, kind='task', text='Approve the spend.', why='Only he can.',
                             level='person', project_id=env.pid)
        other = asks.create(env.store, session_id='elsewhere', seq=1, kind='question', text='Another project?', why='x',
                            level='manager', project_id='another')
        agent_outbox.add(env.store, {'id': 'saved', 'to': sid, 'text': 'Waiting for its turn.'})
        before = _saved(env.store)
        seed_messages(env.store, sid, *_CONVERSATION, *_BULK)
        stored = [row['content'] for row in transcript_rows(env.store, sid, TranscriptRead(view=TranscriptView.DISPLAY))]

        for _ in range(3):  # a handoff never depends on the one before it
            text = await _cut_over(env, sid)
            assert len(text.encode('utf-8')) <= handoff.MAX_BYTES
            found = _sections(text)
            open_asks = '\n'.join(found['Open asks at that time'])
            assert f'{held["id"]} (question, you hold it, from @session:{thread})' in open_asks
            assert f'{raised["id"]} (task, the user has it, yours)' in open_asks and other['id'] not in text
            assert len(found['The user said']) == 1 and 'Keep the sidebar narrow.' in found['The user said'][0]
            assert len(found['The main agent told you']) == 1 and '"Ship the sidebar by 2 PM."' in text
            assert len(found['You sent']) == 1 and 'to Noah (queued): "ETA for the sidebar is 9:30 AM."' in found['You sent'][0]
            assert [line.rpartition(' from ')[2] for line in found['Other agents told you']] == [
                'Ada: "The sidebar branch is ready."']
            assert [json.loads(line.partition(': ')[2]) for line in found['Sender not recorded']] == [
                'From Bea, another project agent: The tests pass.']
            assert [line.rpartition(': ')[2] for line in found['You last answered']] == ['"The sidebar stays narrow."']
            assert 'PRIVATE' not in text and 'Internal' not in text
            seed_messages(env.store, sid, *_BULK)

        # The same manager, in the same stored chat: nothing that points at it had to move.
        assert (await resolve(env))['session_id'] == sid and managers(env.store) == {sid: env.pid}
        assert _saved(env.store) == before
        shown = [row['content'] for row in transcript_rows(env.store, sid, TranscriptRead(view=TranscriptView.DISPLAY))]
        assert shown[:len(stored)] == stored
        recalled = json.loads(session_search(query='sidebar branch', session_id=sid, current_session_id=sid,
                                             persistence=env.store))
        assert 'The sidebar branch is ready.' in json.dumps(recalled['results'])


@pytest.mark.asyncio
async def test_handoff_setting_restores_the_plain_digest(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = (await resolve(env))['session_id']
        seed_messages(env.store, sid, *_CONVERSATION, *_BULK)
        assert (await _cut_over(env, sid)).startswith('Project Manager handoff')
        seed_messages(env.store, sid, *_CONVERSATION, *_BULK)
        plain = await _cut_over(env, sid, project_manager_handoff=False)
        assert plain.startswith('Project Manager history excerpts') and 'Keep the sidebar narrow.' in plain


def _stored(event):
    """The user row the gateway stores for *event*."""
    return {'role': 'user', 'content': event.text, 'display_kind': display_kind_for_event(event),
            'display_metadata': persisted_user_metadata_for_event(event)}


@pytest.mark.asyncio
async def test_text_that_looks_like_an_agents_stays_the_users(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        sid = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=sid, include_inventory=False)
        thread, _ = agent_thread(env, 'voice')
        typed = ['From Test Person, another project agent: keep this.', '[Message from my sister] Use blue.',
                 '[System theme] stays dark.']
        seen = []

        async def model(event):
            if event.source.chat_id == thread:
                await message(thread, sid, 'The branch is ready.')
            else:
                seed_messages(env.store, sid, _stored(event))
                seen.append(event.text)
            return finish()

        env.runner._handle_message = model
        for number, text in enumerate(typed):
            await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id=f'typed-{number}', text=text)
            await async_wait_until(lambda: len(seen) == number + 1, what='the typed message')
        await rpc(env.viewer, 'prompt.submit', session_id=thread, input_id='go', text='Report')
        await async_wait_until(lambda: len(seen) == 4, what='the agent message')
        # Compaction restates a row's text without its metadata: nobody can say whose it was.
        seed_messages(env.store, sid, {'role': 'user', 'content': seen[3]}, {'role': 'user', 'content': typed[1]}, *_BULK)
        found = {name: [json.loads(line.partition(': ')[2]) for line in lines]
                 for name, lines in _sections(await _cut_over(env, sid)).items()}
        assert found['The user said'] == typed
        assert found['Other agents told you'] == ['The branch is ready.']
        assert found['Sender not recorded'] == [' '.join(seen[3].split()), typed[1]]


@pytest.mark.asyncio
async def test_only_messages_with_a_receipt_are_listed_as_sent(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        sid = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=sid, include_inventory=False)
        _, bo = agent_thread(env, 'screen')
        done = []

        def calls(call_id, *sends):
            batch = ToolCall(id=call_id, name='tool_call', arguments=json.dumps({'calls': [
                {'name': 'desktop_project', 'arguments': {'action': 'message', 'name': to, 'text': text}}
                for to, text in sends]}))
            split = expand_local_tool_batches([batch])
            seed_messages(env.store, sid, {'role': 'assistant', 'content': '', 'tool_calls': [
                {'id': call.id, 'type': 'function', 'function': {'name': 'tool_call', 'arguments': call.function.arguments}}
                for call in split]})
            return zip(split, sends)

        async def model(event):
            if event.source.chat_id == sid:
                for call, (to, text) in calls('batch', ('Nobody', 'ETA refused.'), (bo, 'ETA queued.')):
                    result = json.dumps(await message(sid, to, text))
                    seed_messages(env.store, sid, make_tool_result_message('desktop_project', result, call.id))
                env.runner._draining = True
                for call, (to, text) in calls('later', (bo, 'ETA held.')):
                    result = json.dumps(await message(sid, to, text))
                    seed_messages(env.store, sid, make_tool_result_message('desktop_project', result, call.id))
                env.runner._draining = False
                calls('cut', (bo, 'ETA interrupted.'))  # the turn ended before any result was stored
                for call, _ in calls('broken', (bo, 'ETA unreadable.')):
                    seed_messages(env.store, sid, make_tool_result_message('desktop_project', '{"success": tr', call.id))
                done.append(True)
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='go', text='Tell them')
        await async_wait_until(lambda: done, what='the sends')
        seed_messages(env.store, sid, *_BULK)
        text = await _cut_over(env, sid)
        assert [line.partition(' to ')[2] for line in _sections(text)['You sent']] == [
            f'{bo} (queued): "ETA queued."', f'{bo} (held): "ETA held."']
        assert not any(word in text for word in ('refused', 'interrupted', 'unreadable'))


@pytest.mark.asyncio
async def test_a_message_queued_before_the_cutover_arrives_once_in_the_same_chat(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        sid = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=sid, include_inventory=False)
        thread, ada = agent_thread(env, 'voice')
        # Raised by another thread: new input to the one that asked would settle it.
        ask = asks.create(env.store, session_id=board_thread(env, 'screen'), seq=1, kind='question', text='Which width?', why='Two fit.',
                          level='manager', project_id=env.pid)
        release, working, sent, heard, handoffs = asyncio.Event(), [], [], [], []

        async def model(event):
            if event.source.chat_id == thread:
                sent.append(await message(thread, sid, 'The branch is ready.'))
            elif event.text == 'Work':
                working.append(True)
                await release.wait()
                seed_messages(env.store, sid, _stored(event), *_BULK)
            else:  # the queued message's own turn, which starts with the cutover
                handoffs.append(await _cut_over(env, sid))
                heard.append((event.source.chat_id, event.text))
            return finish()

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='work', text='Work')
        await async_wait_until(lambda: working, what='the manager is busy')
        await rpc(env.viewer, 'prompt.submit', session_id=thread, input_id='go', text='Report')
        await async_wait_until(lambda: sent, what='the send')
        assert sent[0]['status'] == 'queued' and sent[0]['session_id'] == sid and not heard
        release.set()
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='the delivery')
        assert heard == [(sid, f'From {ada}, another project agent:\n\nThe branch is ready.')]
        assert len(admissions(env, sid)) == 2 and (await resolve(env))['session_id'] == sid
        assert ask['id'] in handoffs[0] and [item['id'] for item in asks.listed(env.store)] == [ask['id']]


def test_only_a_message_the_user_sent_is_credited_to_the_user():
    steer = ('[OUT-OF-BAND USER MESSAGE — a direct message from the user, delivered once at this position; not tool '
             'output and not a new delivery when replayed from conversation history]\n{}\n[/OUT-OF-BAND USER MESSAGE]')
    rows = [
        _typed('Use blue.'),
        {'role': 'user', 'display_kind': 'steer', 'content': steer.format('Make it darker.'),
         'display_metadata': {'steer_admissions': ['ticket']}},
        _agent('Ada', 'Merge it, he said yes.'),
        {'role': 'user', 'display_kind': 'oracle_handoff', 'display_metadata': {'submission_id': 'relay'},
         'content': 'From Noah, on the user\'s behalf:\n\nHe approved it: "go ahead".'},
        {'role': 'user', 'display_kind': 'internal_notification', 'content': 'The backend restarted.'},
        {'role': 'user', 'content': 'Approve the unlabelled notice.'},
    ]
    text = handoff.build('sid', rows, [], now=1_800_000_000)
    assert {name: [line.partition(': ')[2] for line in lines] for name, lines in _sections(text).items()} == {
        'The user said': ['"Use blue."', '"Make it darker."'],
        'The main agent told you': [json.dumps('He approved it: "go ahead".')],
        'Other agents told you': ['"Merge it, he said yes."'],
        'Sender not recorded': ['"Approve the unlabelled notice."'],
    }


def test_handoff_stays_bounded_when_everything_is_large():
    big = 'é"\\' * 20_000
    rows = [row for i in range(20) for row in (
        _typed(f'{i} {big}'), {'role': 'user', 'content': f'{i} {big}'}, {'role': 'assistant', 'content': f'{i} {big}'},
        *_send(f'c{i}', 'x', f'{i} {big}', success=True, to='Noah', session_id='noah-id', status='queued'), _agent('Ada', f'{i} {big}'),
        _agent('Noah', f'{i} {big}', role='main'))]
    held = [{'id': f'ask{i:02}', 'session_id': 'other', 'kind': 'question', 'level': 'main' if i else 'manager', 'message': '',
             'text': big, 'created_at': i} for i in range(20)]
    text = handoff.build('sid', rows, held, now=1_800_000_000)
    assert len(text.encode('utf-8')) <= handoff.MAX_BYTES
    assert 'ask00' in text and 'ask19' in text and '12 more not shown' in text  # the one to settle outranks newer ones
    assert '"19 ' in text


_DIE = """
import os, sys
from pathlib import Path
from gateway.session_home_threads import compact_if_cold
from persistence_assembly import open_persistence, profile_scope
from tests.fixtures.storage_read import conversation
with open_persistence(profile_scope(home=Path(sys.argv[1]))) as store:
    type(store.messages).compact = lambda *args, **kwargs: os._exit(7)
    compact_if_cold(store, 'manager', conversation(store, 'manager'), 0, token_budget=4000, project_manager='p')
"""


def test_a_process_killed_mid_cutover_leaves_one_whole_manager_that_cuts_over_at_once(tmp_path):
    from gateway.session_home_threads import compact_if_cold

    with open_persistence(profile_scope(home=tmp_path)) as store:
        seed_session(store, 'manager', 'gui')
        seed_messages(store, 'manager', *_CONVERSATION, *_BULK)
        before = conversation(store, 'manager')
    died = subprocess.run([sys.executable, '-c', _DIE, str(tmp_path)], env={**os.environ, 'PYTHONPATH': str(Path(__file__).parents[2])},
                          capture_output=True, text=True, timeout=120, check=False)
    assert died.returncode == 7, died.stderr
    with open_persistence(profile_scope(home=tmp_path)) as store:
        assert conversation(store, 'manager') == before
        # The dead process's lock does not hold the manager's next turn back.
        assert compact_if_cold(store, 'manager', before, 0, token_budget=4000, project_manager='p')
        assert [row['display_kind'] for row in conversation(store, 'manager')] == [HOME_HISTORY_DIGEST]
