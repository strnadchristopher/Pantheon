"""Oracle handoffs, reporting, and overview through canonical gateway admissions."""
import asyncio
import json
from dataclasses import replace
from types import SimpleNamespace

import pytest

from gateway import session_home_dispatch as dispatch, session_home_overview as overview
from gateway import session_home_projects as reports, session_project_manager_supervisor as supervisor
from gateway.response_filters import display_kind_for_event
from gateway.session_authority import SessionAuthority
from gateway.session_contract import SessionRef
from gateway.session_local import create_local_session
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.fixtures.storage_read import transcript_rows
from tests.fixtures.storage_seed import seed_messages, seed_session
from tests.gateway.test_home_dispatch import _tool, rpc
from tests.gateway.test_project_manager import project_gateway, resolve, tool_call
from tests.gateway.test_shared_home import _resume, _viewer, synthetic_owner
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def _home_notes(env, sid):
    notes = [row for row in transcript_rows(env.store, sid) if 'home_project' in (row.get('display_metadata') or {})]
    assert all(row['role'] == 'assistant' for row in notes)
    return [row['display_metadata']['home_project'] for row in notes]


def _updates(env, sid):
    return [row for row in env.store.admissions.list(session_id=sid) if row.request_id.startswith('["home-completion",')]


def _card(db, env, pid, cid, status, *, session=None, at=None):
    at = at or project_board.now()
    db.execute('''INSERT INTO project_cards(project_id,id,owner,session_id,body,title,status,detail,created_at,moved_at)
                  VALUES (?,?,?,?,?,?,?,?,?,?)''',
               (pid, cid, env.owner.subject, session, '', cid + 't' * 180, status, 'Which sample? ' * 50, at, at))


@pytest.mark.asyncio
async def test_oracle_handoff_is_authorized_idempotent_and_gets_one_reply(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(dispatch, 'host_owner_subject', lambda: env.owner.subject)
        monkeypatch.setattr(reports, 'WINDOW', 0)
        parent = (await _resume(env.viewer))['session_id']
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        manager_started, release = asyncio.Event(), asyncio.Event()
        launches, updates = [], []
        message = 'Check the fixture and keep the existing convention.'
        answer = 'The sample passed. ' + 'Verified a detail. ' * 40

        async def model(event):
            sid = event.source.chat_id
            if sid != parent:
                assert event.text == "From Oracle, on the user's behalf:\n\n" + message
                assert display_kind_for_event(event) == 'oracle_handoff'
                seed_messages(env.store, sid, {'role': 'user', 'content': event.text,
                                               'display_kind': display_kind_for_event(event)})
                await asyncio.to_thread(_tool, env.authority, env.runner, event)
                result = await asyncio.to_thread(tool_call, env, event, 'project_notes',
                                                 {'action': 'write', 'text': 'Keep the existing convention.'})
                assert 'error' not in result
                manager_started.set()
                await release.wait()
                return answer
            if event.internal:
                assert event.turn_origin() == 'home_completion'
                assert event.reply_expected
                await asyncio.to_thread(_tool, env.authority, env.runner, event)
                updates.extend(json.loads(event.text.partition('\n\n')[2]))
                return 'The manager verified the sample.'
            if event.text == 'Background widget':
                await asyncio.to_thread(_tool, env.authority, env.runner, event)
                return 'Acknowledged.'
            for project in ('Unknown', ' Sample project ', env.pid):
                result = await asyncio.to_thread(_tool, env.authority, env.runner, event,
                                                 {'project': project, 'text': message}, name='home_project')
                if project == 'Unknown':
                    assert 'error' in result
                else:
                    launches.append(result)
            return 'Handed the request to the Project Manager.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='widget', text='Background widget',
                  display_kind='hidden')
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='handoff', text='Check the sample project.')
        try:
            await asyncio.wait_for(manager_started.wait(), 10)
            await async_wait_until(lambda: not env.store.admissions.list(session_id=parent), what='Oracle turn settled')
            sid = launches[0]['session_id']
            assert [r['session_ref'] for r in launches] == [f'@session:{sid}'] * 2
            assert (await resolve(env))['session_id'] == sid
            await rpc(env.viewer, 'session.resume', session_id=sid, include_inventory=False)
            forged = await env.viewer.dispatch({'id': 1, 'method': 'prompt.submit', 'params': {
                'session_id': sid, 'input_id': 'forged', 'text': message, 'display_kind': 'oracle_handoff'}})
            assert forged['error']['data']['reason'] == 'invalid_params'
            assert len(env.store.admissions.list(session_id=sid, pending_only=False)) == 1
            assert _home_notes(env, parent) == []
        finally:
            release.set()
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='manager reply settled')
        await supervisor._observe(env.authority)
        await async_wait_until(lambda: not env.store.admissions.list(session_id=parent), what='Oracle update settled')
        await supervisor._observe(env.authority)
        assert _home_notes(env, parent) == [{'project': env.pid, 'name': 'Sample project', 'manager_session': sid,
                                             'kind': 'reply', 'line': answer[:280]}]
        assert len(updates) == 1 and updates[0]['session_ref'] == f'@session:{sid}'
        assert len(env.store.admissions.list(session_id=sid, pending_only=False)) == 1


@pytest.mark.asyncio
async def test_oracle_batches_board_reports_and_holds_one_update_turn(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        home = (await _resume(env.viewer))['session_id']
        viewing = (await resolve(env))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=viewing, include_inventory=False)
        with projects_db.connect_closing(tmp_path / 'projects.db') as db:
            other = projects_db.create_project(db, name='Other')
            another = projects_db.create_project(db, name='Another')
            with write_txn(db):
                _card(db, env, env.pid, 'Viewed', 'needs_you')
                _card(db, env, other, 'Check A', 'needs_you')
                _card(db, env, other, 'Check B', 'needs_you')
                _card(db, env, another, 'Check C', 'needs_you')
                for i in range(2):
                    sid = seed_session(env.store, f'finished-{i}', 'gui')
                    _card(db, env, other, f'Finished {i}', 'done', session=sid)

        monkeypatch.setattr(reports, 'WINDOW', 3600)
        await supervisor._observe(env.authority)
        assert env.store.admissions.list(session_id=home) == []
        monkeypatch.setattr(reports, 'WINDOW', 0)
        await supervisor._observe(env.authority)
        update, = _updates(env, home)
        facts = json.loads(update.payload['text'].partition('\n\n')[2])
        assert {fact['name'] for fact in facts} == {'Other', 'Another'}
        assert all(fact['kind'] == 'needs_you' for fact in facts)
        assert len(env.store.admissions.list(session_id=home)) == 5  # four notes, one model turn

        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            _card(db, env, other, 'New decision', 'needs_you')
        await supervisor._observe(env.authority)
        assert len(_updates(env, home)) == 1

        ran = []

        async def model(event):
            assert event.turn_origin() == 'home_completion'
            await asyncio.to_thread(_tool, env.authority, env.runner, event)
            ran.append(event.text)
            return 'The projects need a decision.'

        env.runner._handle_message = model
        ref = SessionRef(env.authority.profile_id, home)
        await asyncio.wait_for(env.authority._drain(ref), 10)
        assert len(ran) == 1
        notes = _home_notes(env, home)
        assert sorted((n['name'], n['kind']) for n in notes) == [
            ('Another', 'needs_you'), ('Other', 'finished'), ('Other', 'needs_you'),
            ('Other', 'needs_you'), ('Sample project', 'needs_you'),
        ]
        assert sum('(+1 more)' in n['line'] for n in notes) == 2
        await supervisor._observe(env.authority)
        second, = _updates(env, home)
        assert 'New decision' in second.payload['text']
        await asyncio.wait_for(env.authority._drain(ref), 10)
        assert len(ran) == 2 and _home_notes(env, home) == notes


@pytest.mark.asyncio
async def test_overview_and_guidance_order_projects_and_bound_payloads(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(overview, 'host_owner_subject', lambda: env.owner.subject)
        monkeypatch.setattr(dispatch, 'host_owner_subject', lambda: env.owner.subject)
        home = (await _resume(env.viewer))['session_id']
        sid = (await resolve(env))['session_id']
        with projects_db.connect_closing(tmp_path / 'projects.db') as db:
            running = projects_db.create_project(db, name='Running')
            for i in range(198):
                projects_db.create_project(db, name=f'Project {i}' + 'a' * 350)
            at = project_board.now()
            with write_txn(db):
                for i in range(5):
                    _card(db, env, env.pid, f'Need {i}', 'needs_you', at=at + i)
                _card(db, env, env.pid, 'Next', 'todo')
                _card(db, env, env.pid, 'Review', 'pr_open')
                linked = create_local_session(env.authority, env.owner, {'source': 'gui', 'request_id': 'project-thread',
                                                                        'project_id': running, 'model': 'fixture'})
                _card(db, env, running, 'Active', 'running', session=linked.session_id, at=at + 100)
        phases = [('new', False), ('blocked', False), ('started', True)]
        active = {seed_session(env.store, f'loose-{i}', 'gui'): {
            'title': 'Loose assignment', 'principal': env.owner.subject, 'phase': phases[i % 3][0],
            'stalled': phases[i % 3][1], 'detail': 'Pick a sample. ' * 90,
        } for i in range(35)}
        active[linked.session_id] = {'title': 'Project work', 'principal': env.owner.subject, 'phase': 'started'}
        env.store.state_meta.set(dispatch._ACTIVE, json.dumps(active))

        assert 'home-overview-v1' in (await rpc(env.viewer, 'runtime.describe'))['capabilities']
        result = await rpc(env.viewer, 'home.overview')
        projects, threads = result['projects'], result['threads']
        assert len(projects) == 50 and projects[1]['id'] == running
        assert projects[0]['id'] == env.pid and projects[0]['manager_session'] == sid
        assert projects[1]['manager_session'] is None
        assert projects[0]['counts'] == {'needs_you': 5, 'running': 0, 'pr_open': 1, 'todo': 1}
        assert [n['card'] for n in projects[0]['needs']] == ['Need 4', 'Need 3', 'Need 2']
        assert all(n['session'] is None and len(n['title']) <= 80 and len(n['detail']) <= 160 for n in projects[0]['needs'])
        assert len(threads) == 35 and {thread['phase'] for thread in threads} == {'started', 'blocked', 'stalled'}
        assert all(thread['session'] != linked.session_id for thread in threads)
        guidance = dispatch.guidance(env.authority, home)
        project_line, thread_line = guidance.splitlines()[-2:]
        assert len(project_line) <= 3000
        project_data = json.loads(project_line.split(': ', 1)[1])
        assert 0 < len(project_data) <= 12 and project_data[0]['id'] == env.pid
        assert all(len(p['needs']) <= 3 for p in project_data)
        assert 0 < len(json.loads(thread_line.split(': ', 1)[1])) <= 30

        outsider = _viewer(env.authority, replace(env.owner, subject='another-person'), [])
        try:
            denied = await outsider.dispatch({'id': 1, 'method': 'home.overview', 'params': {}})
            assert denied['error']['data']['reason'] == 'permission_denied'
        finally:
            await outsider.close()

        clock = SimpleNamespace(value=1.0)
        monkeypatch.setattr(overview, 'time', SimpleNamespace(monotonic=lambda: clock.value))

        def count(key):
            return sum(bool(frame.get('params', {}).get('payload', {}).get(key)) for frame in env.frames)

        async def changes():
            # Each peer's mailbox is ordered and written by its own thread: a marker published
            # after the overview events arrives after them.
            marked = count('transcript_changed')
            env.authority.sessions[home].event_stream.publish(home, {'transcript_changed': True},
                                                              event_type='session.updated')
            await async_wait_until(lambda: count('transcript_changed') > marked, what='events delivered')
            return count('overview_changed')

        await overview.publish_change(env.authority, home, env.owner.subject)
        await rpc(env.viewer, 'projects.board.save', project_id=env.pid, id='another', body='A second To Do')
        await overview.publish_change(env.authority, home, env.owner.subject)
        assert await changes() == 1
        clock.value += 1
        await overview.publish_change(env.authority, home, env.owner.subject)
        assert await changes() == 2
        clock.value += 1
        await overview.publish_change(env.authority, home, env.owner.subject)
        assert await changes() == 2
