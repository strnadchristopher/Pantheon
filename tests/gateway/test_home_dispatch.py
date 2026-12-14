"""Home tool calls through real admissions, profile stores and native session routes."""
import asyncio
import json
import threading
from dataclasses import replace
from types import SimpleNamespace

import pytest

from gateway import project_board_sessions, session_home_dispatch as dispatch
from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authority import SessionAuthority
from gateway.session_local import create_local_session
from gateway.session_policy import policy_for_source
from gateway.session_results import execution_result
from hermes_cli import projects_db
from persistence.authority.vocabulary import HOME_SESSION_KEY
from persistence_assembly import close_stores_under
from tests.fixtures.storage_read import transcript_rows
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_shared_home import _local, _resume, _viewer, synthetic_owner
from tests.waiting import async_wait_until
from tools.registry import registry
from tools.schemas import get_tool_definitions

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


async def rpc(viewer, method, **params):
    response = await viewer.dispatch({'id': 1, 'method': method, 'params': params})
    assert 'result' in response, response
    return response['result']


def _tool(authority, runner, event, action=None):
    sid = event.source.chat_id
    ctx = SimpleNamespace(session_id=sid, enabled_toolsets=[])
    with dispatch.tool_scope(ctx, (authority, sid, authority.executing[sid]), policy_for_source(runner, event.source)):
        if action is not None:
            assert dispatch.TOOL in {item['function']['name'] for item in (
                get_tool_definitions(enabled_toolsets=ctx.enabled_toolsets, quiet_mode=True,
                                     skip_tool_search_assembly=True) or [])}
            return json.loads(registry.dispatch(dispatch.TOOL, action, session_id=sid))
        assert registry.get_entry(dispatch.TOOL) is None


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
    task_runs, launches = [], []
    store = authority.persistence

    try:
        (home / 'packaging').mkdir()
        with projects_db.connect_closing(home / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Release packaging', primary_path=str(home / 'packaging'),
                                             instructions='Keep fixture artifacts local.')
        parent = (await _resume(viewer))['session_id']
        brief = 'Verify packaging using the sample only. Keep changes within the project.'

        async def model(event):
            sid = event.source.chat_id
            if sid == parent:
                assert not event.internal, 'Home task notices must never invoke the model'
                if event.text == 'Can I keep chatting here?':
                    seed_messages(store, sid, {'role': 'assistant', 'content': 'Yes.'})
                    return 'Yes.'
                args = dict(title='Check release packaging', brief=brief, project='packaging')
                with monkeypatch.context() as offline:
                    offline.setattr(authority, '_loop', None)
                    refused = await asyncio.to_thread(_tool, authority, runner, event, args)
                    assert 'No task was started' in refused['error']
                invalid = await asyncio.to_thread(_tool, authority, runner, event, dict(args, project='unknown'))
                assert 'error' in invalid
                for title in (args['title'], 'A duplicate title for the same work'):
                    launches.append(await asyncio.to_thread(_tool, authority, runner, event, dict(args, title=title)))
                return 'The packaging task was started.'
            task_runs.append(sid)
            assert brief in event.text
            assert 'Keep fixture artifacts local.' in event.text
            assert f'@session:{parent}' in event.text
            await asyncio.to_thread(_tool, authority, runner, event)
            seed_messages(store, sid, {'role': 'user', 'content': event.text})
            child_started.set()
            await release.wait()
            answer = 'The sample is missing.' if fails else 'The sample passed.'
            if not fails:
                # A successful answer alone waits for review. Declare the finished board task
                # just as the agent does through desktop_project complete.
                await asyncio.to_thread(project_board_sessions.complete_from_agent, authority, sid)
            execution_result.get()['result'] = {'final_response': answer, 'failed': fails}
            seed_messages(store, sid, {'role': 'assistant', 'content': answer})
            return answer

        runner._handle_message = model
        await rpc(viewer, 'prompt.submit', session_id=parent, input_id='launch', text='Please verify the packaging.')
        await asyncio.wait_for(child_started.wait(), timeout=10)
        await async_wait_until(lambda: len(launches) == 2, what='both calls return receipts')
        sid = launches[0]['session_id']
        assert sid != parent == authority.persistence.state_meta.get(HOME_SESSION_KEY)
        assert [launch['session_id'] for launch in launches] == [sid, sid]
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
        await async_wait_until(lambda: _notices(transcript_rows(store, parent)), what='start notice is durable')

        phases = ['started', 'finished']
        if fails:
            # The child is waiting for a real native control. Home tells the user once.
            prompt = SimpleNamespace(clarify_id='packaging-question', question='Which sample?',
                                     choices=['A', 'B'], multi_select=False, event=threading.Event())
            authority.sessions[sid].controls.register_clarify(sid, admission.generation, prompt)
            await async_wait_until(lambda: len(_notices(transcript_rows(store, parent))) == 2,
                                   what='blocked notice is durable')
            prompt.event.set()
            phases.insert(1, 'blocked')
            prompt = SimpleNamespace(clarify_id='packaging-followup', question='Which target?',
                                     choices=['A', 'B'], multi_select=False, event=threading.Event())
            authority.sessions[sid].controls.register_clarify(sid, admission.generation, prompt)
            await async_wait_until(lambda: len(_notices(transcript_rows(store, parent))) == 3,
                                   what='a second prompt needs its own notice')
            prompt.event.set()
            phases.insert(2, 'blocked')

        # Rebuild the supervisor from persisted state while the child outlives both viewers.
        await task_viewer.close()
        watcher = authority._home_dispatch_supervisor
        watcher.cancel()
        await asyncio.gather(watcher, return_exceptions=True)
        release.set()
        await async_wait_until(lambda: not store.admissions.list(session_id=sid), what='task settled')
        await dispatch.recover_supervision(authority)
        await asyncio.wait_for(authority._home_dispatch_supervisor, timeout=12)
        await async_wait_until(lambda: not store.admissions.list(session_id=parent), what='notices settled')
        for _ in range(2):
            snapshot = await _resume(viewer)
            notices = _notices(snapshot['messages'])
            assert [row['display_metadata']['home_task']['phase'] for row in notices] == phases
            assert [row['display_metadata']['home_task']['phase']
                    for row in _notices(snapshot['display_messages'])] == phases
            assert all(row['role'] == 'assistant' and row['display_metadata']['home_task']['session'] == sid
                       for row in notices)
            assert ('The sample is missing.' if fails else 'The sample passed.') in notices[-1]['content']
        assert task_runs == [sid]
        board = await rpc(viewer, 'projects.board.list', project_id=pid)
        assert board['cards'][0]['status'] == ('needs_you' if fails else 'done')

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
            await asyncio.to_thread(_tool, authority, runner, event)
            seen.append(event.text)
            return 'Ordinary reply'

        runner._handle_message = model
        await rpc(viewer, 'prompt.submit', session_id=ordinary.session_id, input_id='regular', text='Do the work.')
        await rpc(viewer, 'prompt.submit', session_id=home, input_id='hidden', text='Widget update', display_kind='hidden')
        await rpc(restricted, 'prompt.submit', session_id=home, input_id='restricted', text='Restricted input')
        await async_wait_until(lambda: len(seen) == 3, what='ordinary, widget and restricted turns all run')
        assert set(seen) == {'Do the work.', 'Widget update', 'Restricted input'}
        assert not getattr(authority, '_home_dispatch_supervisor', None)
    finally:
        await _stop(authority)
        await restricted.close()
        await viewer.close()
        close_stores_under(tmp_path)
