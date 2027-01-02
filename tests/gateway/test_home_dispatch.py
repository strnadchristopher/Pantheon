"""Home tool calls through real admissions, profile stores and native session routes."""
import asyncio
import json
import re
import threading
from dataclasses import replace
from types import SimpleNamespace

import pytest

from agent.turn_iteration_prep import _inject_pending_steer
from agent.interrupt_control import InterruptControlMixin
from gateway import asks, project_board_sessions, session_home_dispatch as dispatch
from gateway.response_filters import display_kind_for_event
from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authority import SessionAuthority
from gateway.session_controls import AuthorityConnection
from gateway.session_local import create_local_session
from gateway.session_policy import policy_for_source
from gateway.session_results import execution_result
from hermes_cli import projects_db
from persistence.authority.vocabulary import HOME_SESSION_KEY
from persistence_assembly import close_stores_under
from tests.fixtures.storage_read import transcript_rows
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_shared_home import _local, _resume, _viewer, synthetic_owner
from tests.gateway.thread_routing_fixtures import seed_thread_subscription
from tests.waiting import async_wait_until
from tools.registry import registry
from tools.schemas import get_tool_definitions

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


async def rpc(viewer, method, **params):
    response = await viewer.dispatch({'id': 1, 'method': method, 'params': params})
    assert 'result' in response, response
    return response['result']


def _tool(authority, runner, event, action=None, *, name='home_dispatch'):
    sid = event.source.chat_id
    ctx = SimpleNamespace(session_id=sid, enabled_toolsets=[], disabled_toolsets=[])
    with dispatch.tool_scope(ctx, (authority, sid, authority.executing[sid]), policy_for_source(runner, event.source)):
        if action is not None:
            assert name in {item['function']['name'] for item in (
                get_tool_definitions(enabled_toolsets=ctx.enabled_toolsets, quiet_mode=True,
                                     skip_tool_search_assembly=True) or [])}
            return json.loads(registry.dispatch(name, action, session_id=sid))
        assert registry.get_entry(dispatch.TOOL) is None
        assert registry.get_entry('home_steer') is None
        assert registry.get_entry('home_project') is None
        if event.internal and event.turn_origin() == 'home_completion':
            assert {item['function']['name'] for item in get_tool_definitions(
                enabled_toolsets=ctx.enabled_toolsets, disabled_toolsets=ctx.disabled_toolsets, quiet_mode=True,
                skip_tool_search_assembly=True)} == {'desktop_project'}


async def _stop(authority):
    watcher = getattr(authority, '_home_dispatch_supervisor', None)
    if watcher is not None:
        watcher.cancel()
        await asyncio.gather(watcher, return_exceptions=True)
    tasks = [s.task for s in authority.sessions.values() if s.task and not s.task.done()]
    if tasks:
        await asyncio.wait_for(asyncio.gather(*tasks), timeout=10)


def _notices(rows):
    return [row for row in rows if 'home_task' in (row.get('display_metadata') or {})]


@pytest.mark.asyncio
async def test_home_dispatch_session_link_resolves_and_opens_while_queued(tmp_path, monkeypatch):
    schedule = SessionAuthority._schedule
    runner, authority, _, actor = await _local(tmp_path, monkeypatch)
    authority.profile_id = str(tmp_path)
    viewer = AuthorityConnection(authority, SimpleNamespace(write=lambda frame: True), {
        'provider': 'local', 'user_id': actor.subject, 'profile_id': authority.profile_id,
        'instance_id': authority.instance_id, 'capabilities': _PURPOSE_CAPABILITIES['interactive'],
        'native_bootstrap': True,
    })
    monkeypatch.setattr(dispatch, 'host_owner_subject', lambda: actor.subject)

    try:
        parent = (await _resume(viewer))['session_id']
        seed_thread_subscription(authority.persistence.scope.profile_dir, monkeypatch)

        def schedule_home(self, ref):
            if ref.session_id == parent:
                schedule(self, ref)

        monkeypatch.setattr(SessionAuthority, '_schedule', schedule_home)

        async def model(event):
            launch = await asyncio.to_thread(_tool, authority, runner, event,
                                             dict(title='Merge 12 PRs', brief='Process the sample queue.'))
            assert 'session_ref' in launch, launch
            reply = f"I started a session to merge all 12 PRs: {launch['session_ref']}"
            seed_messages(authority.persistence, parent, {'role': 'assistant', 'content': reply})
            return reply

        runner._handle_message = model
        await rpc(viewer, 'prompt.submit', session_id=parent, input_id='launch', text='Do the work.')
        await async_wait_until(lambda: not authority.persistence.admissions.list(session_id=parent),
                               what='Home reply settled')
        snapshot = await _resume(viewer)
        # The supervisor's start notice is asynchronous (see the notice test below) and may land first.
        assistant = [row for row in snapshot['display_messages'] if row['role'] == 'assistant']
        reply, = [row['text'] for row in assistant if row not in _notices(assistant)]
        link = re.search(r'@session:(local-[0-9a-f]{64})$', reply)
        assert link is not None, reply
        sid = link[1]
        assert all(row['display_metadata']['home_task'] == {'phase': 'started', 'session': sid, 'title': 'Merge 12 PRs'}
                   for row in _notices(assistant))
        admission, = authority.persistence.admissions.list(session_id=sid)
        assert admission.status == 'queued'

        # The GPUI link lookup and the sidebar picker send different requests.
        picker = await rpc(viewer, 'session.list', scope='stored', picker=True, query=sid)
        assert picker['sessions'] == []
        page = await rpc(viewer, 'session.list', scope='stored', query=sid, limit=20, compact=True)
        row, = page['sessions']
        assert (row['session_id'], row['title']) == (sid, 'Merge 12 PRs')
        resumed = await rpc(viewer, 'session.resume', session_id=row['session_id'], include_inventory=False)
        assert resumed['session_id'] == sid
        assert resumed['pending'][0]['status'] == 'queued'
    finally:
        await _stop(authority)
        await viewer.close()
        close_stores_under(tmp_path)


@pytest.mark.asyncio
@pytest.mark.parametrize('fails', [False, True])
async def test_home_dispatch_creates_one_running_project_chat_and_returns_one_durable_outcome(
        tmp_path, monkeypatch, fails):
    schedule = SessionAuthority._schedule
    home = tmp_path / 'work'
    home.mkdir()
    monkeypatch.setattr(dispatch, 'host_owner_subject', lambda: 'test-owner')
    runner, authority, _, actor = await _local(home, monkeypatch)
    monkeypatch.setattr(SessionAuthority, '_schedule', schedule)
    authority.profile_id = str(home)
    actor = replace(actor, profile_id=str(home), capabilities=_PURPOSE_CAPABILITIES['interactive'])
    viewer = _viewer(authority, actor, [])
    task_viewer = _viewer(authority, actor, [])
    release = asyncio.Event()
    child_started = asyncio.Event()
    task_runs, launches, corrections = [], [], []
    summaries = []
    steer_text = 'Check the low-risk sample first, then run one combined check.'

    class TaskAgent(InterruptControlMixin):
        _execution_thread_id = None

        def _flush_messages_to_session_db(self, messages):
            return True

    task_agent = TaskAgent()
    store = authority.persistence

    try:
        (home / 'packaging').mkdir()
        with projects_db.connect_closing(home / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Release packaging', primary_path=str(home / 'packaging'),
                                             instructions='Keep fixture artifacts local.')
        parent = (await _resume(viewer))['session_id']
        seed_thread_subscription(authority.persistence.scope.profile_dir, monkeypatch)
        brief = 'Verify packaging using the sample only. Keep changes within the project.'

        async def model(event):
            sid = event.source.chat_id
            if sid == parent:
                if event.internal:
                    assert event.turn_origin() == 'home_completion'
                    assert event.reply_expected and display_kind_for_event(event) == 'hidden'
                    await asyncio.to_thread(_tool, authority, runner, event)
                    batch = json.loads(event.text.partition('\n\n')[2])
                    assert {item['session_ref'] for item in batch} == {item['session_ref'] for item in launches}
                    assert any('Check release packaging' == item['title'] for item in batch)
                    assert any('Published the manifest' in item['result'] for item in batch if item['result'])
                    summary = ('The manifest is published ' + launches[-1]['session_ref'] + '. '
                               + ('Please choose a packaging sample ' if fails else 'The packaging check passed ')
                               + launches[0]['session_ref'] + '.')
                    summaries.append(summary)
                    seed_messages(store, sid, {'role': 'assistant', 'content': summary})
                    return summary
                if event.text == 'Can I keep chatting here?':
                    seed_messages(store, sid, {'role': 'assistant', 'content': 'Yes.'})
                    return 'Yes.'
                if event.text == steer_text:
                    refused = await asyncio.to_thread(
                        _tool, authority, runner, event, {'session_id': parent, 'text': steer_text}, name='home_steer')
                    assert 'error' in refused
                    corrections.append(await asyncio.to_thread(
                        _tool, authority, runner, event,
                        {'session_id': launches[0]['session_ref'], 'text': steer_text}, name='home_steer'))
                    return 'I passed along the correction.'
                args = dict(title='Check release packaging', brief=brief, project='packaging')
                with monkeypatch.context() as offline:
                    offline.setattr(authority, '_loop', None)
                    refused = await asyncio.to_thread(_tool, authority, runner, event, args)
                    assert 'No task was started' in refused['error']
                invalid = await asyncio.to_thread(_tool, authority, runner, event, dict(args, project='unknown'))
                assert 'error' in invalid
                for title in (args['title'], 'A duplicate title for the same work'):
                    launches.append(await asyncio.to_thread(_tool, authority, runner, event, dict(args, title=title)))
                launches.append(await asyncio.to_thread(_tool, authority, runner, event, {
                    'title': 'Publish manifest', 'brief': 'Publish the synthetic manifest.',
                }))
                return 'The packaging task was started.'
            captured = execution_result.get()
            assert captured is not None
            if 'Publish the synthetic manifest.' in event.text:
                await release.wait()
                captured['result'] = {'final_response': 'Published the manifest.', 'failed': False}
                return 'Published the manifest.'
            task_runs.append(sid)
            assert brief in event.text
            assert 'Keep fixture artifacts local.' in event.text
            assert f'@session:{parent}' in event.text
            await asyncio.to_thread(_tool, authority, runner, event)
            seed_messages(store, sid, {'role': 'user', 'content': event.text})
            child_started.set()
            await release.wait()
            if not fails:
                authority.adopt_agent(sid, authority.executing[sid], task_agent)
                await async_wait_until(lambda: getattr(task_agent, '_pending_steer', None), what='the correction reaches the agent')
                messages = [{'role': 'tool', 'content': 'The sample is ready.'}]
                _inject_pending_steer(task_agent, messages, task_agent._drain_pending_steer())
                assert messages[-1]['role'] == 'user' and messages[-1]['display_kind'] == 'steer'
                seed_messages(store, sid, messages[-1])
            answer = 'The sample is missing.' if fails else (
                '**Sample verified**, PR opened.\n\nThe sample passed. Details: https://example.invalid/log')
            if not fails:
                pr = 'https://github.com/Example/Packaging/pull/12'
                seed_messages(store, sid, {'role': 'assistant', 'content': None, 'tool_calls': [
                    {'id': 'pr', 'type': 'function', 'function': {
                        'name': 'terminal', 'arguments': json.dumps({'command': 'gh pr create --fill'})}}]},
                    {'role': 'tool', 'tool_call_id': 'pr', 'tool_name': 'terminal',
                     'content': json.dumps({'output': f'Creating pull request\n{pr}\n', 'exit_code': 0})})
                # A successful answer alone waits for review. Declare the finished board task
                # just as the agent does through desktop_project complete.
                await asyncio.to_thread(project_board_sessions.complete_from_agent, authority, sid)
            captured['result'] = {'final_response': answer, 'failed': fails}
            seed_messages(store, sid, {'role': 'assistant', 'content': answer})
            return answer

        runner._handle_message = model
        await rpc(viewer, 'prompt.submit', session_id=parent, input_id='launch', text='Please verify the packaging.')
        await asyncio.wait_for(child_started.wait(), timeout=10)
        await async_wait_until(lambda: len(launches) == 3, what='all launch calls return receipts')
        sid = launches[0]['session_id']
        manifest = launches[-1]['session_id']
        assert sid != parent == authority.persistence.state_meta.get(HOME_SESSION_KEY)
        assert [launch['session_id'] for launch in launches[:2]] == [sid, sid]
        assert manifest != sid
        admission, = store.admissions.list(session_id=sid, pending_only=False)
        assert admission.status == 'started'
        assert not authority.sessions[sid].subscribers
        assert store.sessions.get(parent).project_id == ''
        assert store.sessions.get(sid).project_id == pid
        attached = await rpc(task_viewer, 'session.resume', session_id=sid, include_inventory=False)
        assert attached['running']
        assert attached['info']['cwd'] == str(home / 'packaging')
        assert attached['info']['title'] == 'Check release packaging'
        board = await rpc(viewer, 'projects.board.list', project_id=pid)
        assert [(card['session_id'], card['status']) for card in board['cards']] == [(sid, 'running')]

        await rpc(viewer, 'prompt.submit', session_id=parent, input_id='keep-chatting',
                  text='Can I keep chatting here?')
        await async_wait_until(lambda: not store.admissions.list(session_id=parent), what='Home is available during work')
        snapshot = await _resume(viewer)
        assert any(row.get('content') == 'Yes.' for row in snapshot['messages'])
        assert task_runs == [sid]
        def packaging_notices(rows):
            return [row for row in _notices(rows) if row['display_metadata']['home_task']['session'] == sid]

        await async_wait_until(lambda: packaging_notices(transcript_rows(store, parent)), what='start notice is durable')
        if not fails:
            await rpc(viewer, 'prompt.submit', session_id=parent, input_id='steer', text=steer_text)
            await async_wait_until(lambda: corrections, what='Home steers the active assignment')
            assert corrections[0]['status'] == 'queued'
            # Its own durable row, which the running turn takes once it has an agent.
            assert [row.status for row in store.admissions.list(session_id=sid, pending_only=False)] == ['started', 'queued']

        phases = ['started', 'finished']
        if fails:
            # The child is waiting for a real native control. Home tells the user once.
            prompt = SimpleNamespace(clarify_id='packaging-question', question='Which sample?',
                                     choices=['A', 'B'], multi_select=False, event=threading.Event())
            authority.sessions[sid].controls.register_clarify(sid, admission.generation, prompt)
            await async_wait_until(lambda: len(packaging_notices(transcript_rows(store, parent))) == 2,
                                   what='blocked notice is durable')
            prompt.event.set()
            phases.insert(1, 'blocked')
            prompt = SimpleNamespace(clarify_id='packaging-followup', question='Which target?',
                                     choices=['A', 'B'], multi_select=False, event=threading.Event())
            authority.sessions[sid].controls.register_clarify(sid, admission.generation, prompt)
            await async_wait_until(lambda: len(packaging_notices(transcript_rows(store, parent))) == 3,
                                   what='a second prompt needs its own notice')
            prompt.event.set()
            phases.insert(2, 'blocked')

        # Rebuild the supervisor from persisted state while the child outlives both viewers.
        await task_viewer.close()
        watcher = authority._home_dispatch_supervisor
        watcher.cancel()
        await asyncio.gather(watcher, return_exceptions=True)
        release.set()
        await async_wait_until(lambda: not any(store.admissions.list(session_id=child) for child in (sid, manifest)),
                               what='both tasks settled')
        # The completion turn must run even if Home itself has no attached viewer.
        await viewer.close()
        await dispatch.recover_supervision(authority)
        await asyncio.wait_for(authority._home_dispatch_supervisor, timeout=12)
        await async_wait_until(lambda: not store.admissions.list(session_id=parent), what='notices settled')
        viewer = _viewer(authority, actor, [])
        assert len(summaries) == 1, 'both assignments should get one Home reply'
        if not fails:
            task_snapshot = await rpc(viewer, 'session.resume', session_id=sid, include_inventory=False,
                                      display_projection=True, display_only=True)
            assert [row['text'] for row in task_snapshot['display_messages']
                    if row.get('display_kind') == 'steer'] == [steer_text]
        for _ in range(2):
            snapshot = await _resume(viewer)
            notices = packaging_notices(snapshot['messages'])
            assert [row['content'] for row in snapshot['messages']
                    if row['role'] == 'assistant' and row['content'] in summaries] == summaries
            assert [row['text'] for row in snapshot['display_messages']
                    if row['role'] == 'assistant' and row['text'] in summaries] == summaries
            assert [row['display_metadata']['home_task']['phase'] for row in notices] == phases
            assert [row['display_metadata']['home_task']['phase']
                    for row in packaging_notices(snapshot['display_messages'])] == phases
            assert all(row['role'] == 'assistant' and row['display_metadata']['home_task']['session'] == sid
                       for row in notices)
            assert ('The sample is missing.' if fails else 'The sample passed.') in notices[-1]['content']
            outcome = notices[-1]['display_metadata']['home_task']
            assert outcome['outcome'] == ('attention' if fails else 'completed')
            if fails:
                assert outcome['recap'] == 'The sample is missing' and 'pr' not in outcome
            else:
                # A recap the reply opened with, plain; the pull request its own call opened.
                assert outcome['recap'] == 'Sample verified, PR opened'
                assert outcome['pr'] == 'https://github.com/Example/Packaging/pull/12'
            assert 'outcome' not in notices[0]['display_metadata']['home_task']
        assert task_runs == [sid]
        board = await rpc(viewer, 'projects.board.list', project_id=pid)
        assert board['cards'][0]['status'] == ('running' if fails else 'done')
        # A task that broke is the main agent's to pick up, who started it, before the person hears of it.
        held = asks.open_for(store, sid)
        assert (held and (held['level'], held['worded'])) == (('main', False) if fails else None)

        # Even the same human on a separate store cannot open the task or receive its notes.
        other_home = tmp_path / 'personal'
        other_home.mkdir()
        with monkeypatch.context() as other_env:
            _, other, _, other_actor = await _local(other_home, other_env)
            other.profile_id = str(other_home)
            other_actor = replace(other_actor, profile_id=str(other_home))
            peer = _viewer(other, other_actor, [])
            try:
                other_snapshot = await _resume(peer)
                assert other_snapshot['session_id'] != parent
                assert other_snapshot['messages'] == []
                denied = await peer.dispatch({'id': 2, 'method': 'session.resume', 'params': {'session_id': sid}})
                assert 'error' in denied
            finally:
                await peer.close()
    finally:
        release.set()
        await _stop(authority)
        await viewer.close()
        await task_viewer.close()
        close_stores_under(tmp_path)


@pytest.mark.asyncio
async def test_ordinary_hidden_and_restricted_inputs_have_no_dispatch_tool(tmp_path, monkeypatch):
    schedule = SessionAuthority._schedule
    monkeypatch.setattr(dispatch, 'host_owner_subject', lambda: 'test-owner')
    runner, authority, _, actor = await _local(tmp_path, monkeypatch)
    monkeypatch.setattr(SessionAuthority, '_schedule', schedule)
    actor = replace(actor, capabilities=dispatch._CAPABILITIES)
    viewer = _viewer(authority, actor, [])
    restricted = _viewer(authority, replace(actor, capabilities=actor.capabilities - {'session:create'}), [])
    seen = []

    try:
        home = (await _resume(viewer))['session_id']
        await _resume(restricted)
        ordinary = create_local_session(authority, actor, {'source': 'gui', 'request_id': 'normal-chat'})
        await rpc(viewer, 'session.resume', session_id=ordinary.session_id, include_inventory=False)

        async def model(event):
            if event.text == 'Viewer without control':
                receipt = await asyncio.to_thread(_tool, authority, runner, event, {'title': ''})
                assert 'short title' in receipt['error']
                ctx = SimpleNamespace(session_id=home, enabled_toolsets=[])
                with dispatch.tool_scope(ctx, (authority, home, authority.executing[home]),
                                         policy_for_source(runner, event.source)):
                    assert registry.get_entry('home_steer') is None
            else:
                await asyncio.to_thread(_tool, authority, runner, event)
            seen.append(event.text)
            return 'Ordinary reply'

        runner._handle_message = model
        await rpc(viewer, 'prompt.submit', session_id=ordinary.session_id, input_id='regular', text='Do the work.')
        await rpc(viewer, 'prompt.submit', session_id=home, input_id='hidden', text='Widget update', display_kind='hidden')
        await rpc(restricted, 'prompt.submit', session_id=home, input_id='restricted', text='Restricted input')
        await rpc(viewer, 'prompt.submit', session_id=home, input_id='no-control', text='Viewer without control')
        await async_wait_until(lambda: len(seen) == 4, what='ordinary, widget and restricted turns all run')
        assert set(seen) == {'Do the work.', 'Widget update', 'Restricted input', 'Viewer without control'}
        assert not getattr(authority, '_home_dispatch_supervisor', None)
    finally:
        await _stop(authority)
        await restricted.close()
        await viewer.close()
        close_stores_under(tmp_path)


@pytest.mark.parametrize('response, expected', [
    ('Sidebar reordered, PR #86 opened.\n\n**Verification:** tests pass.', 'Sidebar reordered, PR #86 opened'),
    ('## Result: **Search** moved above `Home`. The rest follows.', 'Search moved above Home'),
    ('- Recap: [Docs](https://x.invalid) updated', 'Docs updated'),
    ('::blocks{id=ab12}\n\nBuild fixed on Archie.', 'Build fixed on Archie'),
    ('I looked at every row of the sidebar, compared it against the requested order and then moved the search entry '
     'above the home entry, which required changes in three files and a fixture.', None),
    ('Done.', None),
    ('**Done.** Search moved above Home. Tests pass.', 'Search moved above Home'),
    ('[SILENT]', None),
    ('', None),
])
def test_recap_is_a_whole_plain_line_or_nothing(response, expected):
    assert dispatch.recap(response) == expected


def test_a_task_that_never_started_reports_a_non_success_outcome():
    phase, text, details = dispatch._notice(None, 'sid', {'phase': 'started'}, None, {})
    assert phase == 'finished' and details == {'outcome': 'not_started'} and 'completed' not in text


def test_an_unrecorded_action_asks_once_and_keeps_supervising():
    task = {'phase': 'started'}
    row = SimpleNamespace(status='unknown', admission_id='adm-1')
    phase, text, details = dispatch._notice(None, 'sid', task, row, {})
    assert phase == 'blocked' and details == {} and 'completed' not in text
    assert dispatch._notice(None, 'sid', task, row, {}) is None


def test_a_long_result_never_loses_its_middle():
    reply = ' '.join(f'Step {n} is finished and checked.' for n in range(60))
    assert 1400 < len(reply) <= dispatch._RESULT_MAX
    assert dispatch._result_text({'final_response': reply}) == reply
    told = dispatch._result_text({'final_response': reply * 4})
    assert len(told) <= dispatch._RESULT_MAX and told.endswith('checked.') and '…' not in told
