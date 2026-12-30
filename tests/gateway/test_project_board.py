"""Native project cards through the authenticated session gateway and disposable profile stores."""
import asyncio
import json
import threading
from types import SimpleNamespace

import pytest

from agent import title_generator
from gateway import project_board_sessions
from gateway.session_controls import AuthorityConnection
from hermes_cli import fork_subscriptions as subscriptions, project_board, project_pull_request, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway.test_fork_subscriptions import quota_snapshot
from tests.gateway import test_session_assist as assists
from tests.gateway.test_session_assist import CATALOG, create, rpc, run, submit
from tests.gateway.test_session_create_tier_cwd import _runner
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')


assist_environment = assists.env


@pytest.fixture
def env(assist_environment, monkeypatch):
    monkeypatch.setattr(subscriptions, 'summary', lambda config, **kwargs: subscriptions.QuotaSummary(
        quota_snapshot(20, 40, max_used=10), subscriptions.bindings(config)))
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *args, **kwargs: SimpleNamespace(models=CATALOG, verified_models=CATALOG))
    monkeypatch.setattr(title_generator, 'generate_title', lambda *args, **kwargs: None)
    return assist_environment


def test_drafts_are_inert_and_compare_and_swap(env):
    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        params = dict(project_id=pid, id='draft')
        saved = await rpc(env, 'projects.board.save', **params, body='First line\nMore work')
        card = saved['card']
        assert card['title'] == 'First line'
        assert card['session_id'] is None and card['status'] == 'todo'
        assert await rpc(env, 'projects.board.list', project_id=pid) == {'cards': [card]}
        assert (await rpc(env, 'session.list'))['sessions'] == []
        assert env['fake'].calls['route'] == 0
        stale = await env['owner'].dispatch(dict(id=2, method='projects.board.save',
            params={**params, 'body': 'Overwrite', 'revision': card['revision'] - 1}))
        assert stale['error']['data']['reason'] == 'revision_conflict'
    run(go(), env)


def test_untitled_to_do_gets_a_generated_title_without_fencing_out_edits(env, monkeypatch):
    asked, release = [], threading.Event()

    def generate(body, project=None, **kwargs):
        asked.append((body, project))
        release.wait(10)
        return 'Launch party plan'
    monkeypatch.setattr(title_generator, 'generate_title', generate)

    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        # A heading or a short line already names the task; saved first, so a call for them would come first.
        await rpc(env, 'projects.board.save', project_id=pid, id='short', body='Fix login')
        await rpc(env, 'projects.board.save', project_id=pid, id='heading', body='# Party\nbook the room\nand cake')
        body = 'we should probably plan the launch party for next friday\nbook the room'
        card = (await rpc(env, 'projects.board.save', project_id=pid, id='todo', body=body))['card']
        assert card['title'] == 'we should probably plan the launch party for next friday'
        await async_wait_until(lambda: asked)
        assert asked == [(body, 'Synthetic project')]
        release.set()

        async def titles():
            return {c['id']: c for c in (await rpc(env, 'projects.board.list', project_id=pid))['cards']}

        async def titled():
            return (await titles())['todo']['title'] == 'Launch party plan'
        await async_wait_until(titled, what='generated card title')
        cards = await titles()
        listed = cards['todo']
        assert (cards['short']['title'], cards['heading']['title']) == ('Fix login', 'Party')
        assert len(asked) == 1
        # The title is derived: an edit fenced on the revision the person saw still lands.
        assert listed['revision'] == card['revision']
        edited = await rpc(env, 'projects.board.save', project_id=pid, id='todo', body='# Party\nbook it',
                           revision=card['revision'])
        assert edited['card']['title'] == 'Party'
    run(go(), env)


def test_to_do_cards_can_be_deleted_and_started_work_cannot(env):
    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        for cid in ('plain', 'started'):
            await rpc(env, 'projects.board.save', project_id=pid, id=cid, body=f'Task {cid}')
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'started'), status='needs_you')
        assert await rpc(env, 'projects.board.delete', project_id=pid, id='plain') == {'deleted': True}
        # A retried delete (a reply lost to a dropped connection) is not an error.
        assert await rpc(env, 'projects.board.delete', project_id=pid, id='plain') == {'deleted': False}
        refused = await env['owner'].dispatch(dict(id=3, method='projects.board.delete',
                                                   params=dict(project_id=pid, id='started')))
        assert refused['error']['data']['reason'] == 'invalid_params'
        listed = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert [card['id'] for card in listed] == ['started']
    run(go(), env)


def test_deleting_a_shelved_task_keeps_its_chat(env):
    from gateway.session_persistence import authority_persistence

    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        params = dict(project_id=pid, id='item')
        card = (await rpc(env, 'projects.board.save', **params, body='Summarize the synthetic sample'))['card']
        await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='triage')
        await async_wait_until(lambda: not env['authority']._board_jobs, what='board admitted work')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        sid = card['session_id']
        store = authority_persistence(env['authority'])
        await async_wait_until(lambda: not store.admissions.list(session_id=sid), what='failed turn settled')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        todo = (await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='shelve'))['card']
        assert (todo['session_id'], todo['status']) == (sid, 'todo')
        assert sid in project_board_sessions.shelved_sessions(env['home'])
        assert await rpc(env, 'projects.board.delete', **params) == {'deleted': True}
        assert (await rpc(env, 'projects.board.list', project_id=pid))['cards'] == []
        # The chat leaves the board, not the profile: no longer hidden, and resumable.
        assert sid not in project_board_sessions.shelved_sessions(env['home'])
        assert (await rpc(env, 'session.resume', session_id=sid))['session_id'] == sid
    run(go(), env)


def test_cards_keep_time_and_dismissed_done_work_leaves_the_board(env):
    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        params = dict(project_id=pid, id='finished')
        card = (await rpc(env, 'projects.board.save', **params, body='Ship the sample'))['card']
        assert card['created_at'] and card['moved_at'] == card['created_at']
        assert card['dismissed_at'] is None
        refused = await env['owner'].dispatch(dict(id=3, method='projects.board.act',
            params={**params, 'revision': card['revision'], 'action': 'dismiss'}))
        assert refused['error']['data']['reason'] == 'revision_conflict', 'only Done work is dismissed'
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            db.execute('UPDATE project_cards SET moved_at=1 WHERE id=?', ('finished',))
            row = project_board.update(db, project_board.get(db, pid, 'finished'), status='done')
            assert row['moved_at'] > 1, 'a column change records when'
        done, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert done['created_at'] == card['created_at']
        dismissed = (await rpc(env, 'projects.board.act', **params, revision=done['revision'],
                               action='dismiss'))['card']
        assert dismissed['dismissed_at'] and dismissed['status'] == 'done'
        assert (await rpc(env, 'projects.board.list', project_id=pid))['cards'] == []
        again = await env['owner'].dispatch(dict(id=4, method='projects.board.act',
            params={**params, 'revision': dismissed['revision'], 'action': 'dismiss'}))
        assert again['error']['data']['reason'] == 'revision_conflict'
        # Work that moves again (continued elsewhere) returns to the board.
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'finished'), status='running')
        back, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert back['dismissed_at'] is None
    run(go(), env)


def test_legacy_card_table_gains_time_columns(tmp_path):
    import sqlite3
    path = tmp_path / 'projects.db'
    legacy = sqlite3.connect(path)
    legacy.executescript(projects_db.SCHEMA_SQL.replace(
        'created_at INTEGER,\n    moved_at INTEGER,\n    dismissed_at INTEGER,\n', ''))
    legacy.close()
    assert 'dismissed_at' not in {r[1] for r in sqlite3.connect(path).execute('PRAGMA table_info(project_cards)')}
    with projects_db.connect_closing(path) as db:
        columns = {r['name'] for r in db.execute('PRAGMA table_info(project_cards)')}
    assert {'created_at', 'moved_at', 'dismissed_at'} <= columns


@pytest.mark.parametrize('status', ['todo', 'triage', 'running', 'needs_you', 'pr_open', 'done'])
def test_board_uses_current_linked_session_name_without_rewriting_task(env, status):
    async def go():
        sid = await create(env, 'named-board-chat')
        body = 'Original task\nKeep these instructions for retry and editing.'
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        saved = (await rpc(env, 'projects.board.save', project_id=pid, id='named', body=body))['card']
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            row = project_board.get(db, pid, 'named')
            project_board.update(db, row, session_id=sid, status=status)

        async def listed():
            card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
            assert card['body'] == body
            assert card['status'] == status
            return card

        unnamed = await listed()
        assert unnamed['title'] == saved['title']
        for index, name in enumerate(['Launch email plan', 'Updated launch plan']):
            revision = (await rpc(env, 'session.resume', session_id=sid))['revision']
            await rpc(env, 'session.mutate', session_id=sid, request_id=f'name-{index}',
                      expected_revision=revision, operation='rename', payload={'title': name})
            card = await listed()
            assert card['title'] == ('Original task' if status == 'todo' else name)
            assert card['revision'] == unnamed['revision']
        # Polling names must never write session presentation into the saved task.
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            row = project_board.get(db, pid, 'named')
            assert (row['title'], row['body']) == ('Original task', body)
        # A concurrent action holds the card lock: the nonblocking poll still names it.
        from gateway.project_board_rpc import _lock
        async with _lock(env['authority'], (pid, 'named')):
            assert (await listed())['title'] == card['title']
    run(go(), env)


def test_triage_routes_real_chat_and_failure_can_be_shelved_and_retried(env):
    from gateway import asks
    from gateway.session_persistence import authority_persistence

    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        params = dict(project_id=pid, id='item')
        body = 'Summarize the synthetic sample'
        card = (await rpc(env, 'projects.board.save', **params, body=body))['card']
        triage = (await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='triage'))['card']
        assert triage['status'] == 'triage'
        await async_wait_until(lambda: not env['authority']._board_jobs, what='board admitted work')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert card['session_id'], card
        sid = card['session_id']
        store = authority_persistence(env['authority'])
        await async_wait_until(lambda: not store.admissions.list(session_id=sid), what='failed turn settled')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        # A turn that broke is its Project Manager's to pick up, so the person is not flagged yet.
        assert (card['status'], card['detail']) == ('running', 'Its Project Manager is working out what this still needs.'), card
        assert env['fake'].calls['route'] == 1
        snapshot = await rpc(env, 'session.resume', session_id=sid)
        assert snapshot['session_id'] == sid
        await rpc(env, 'session.mutate', session_id=sid, request_id='name-failed-work',
                  expected_revision=snapshot['revision'], operation='rename', payload={'title': 'Sample summary'})
        todo = (await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='shelve'))['card']
        assert (todo['session_id'], todo['body'], todo['status']) == (sid, body, 'todo')
        assert todo['title'] == body
        assert sid not in [r['session_id'] for r in (await rpc(env, 'session.list', scope='stored'))['sessions']]
        reply = await env['owner'].dispatch(dict(id=9, method='prompt.submit',
            params=dict(session_id=sid, input_id='blocked', text='Stay stopped')))
        assert reply['error']['data']['reason'] == 'session_busy'
        restarted = (await rpc(env, 'projects.board.act', **params, revision=todo['revision'], action='triage'))['card']
        assert (restarted['title'], restarted['body']) == ('Sample summary', body)
        await async_wait_until(lambda: not env['authority']._board_jobs and not store.admissions.list(session_id=sid),
                               what='same chat retried')
        assert len(store.admissions.list(session_id=sid, pending_only=False)) == 2
        await rpc(env, 'projects.board.list', project_id=pid)  # the read raises the ask
        asks.climb(store, asks.open_for(store, sid)['id'], 'person', 'This task keeps failing.')
        failed, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert (failed['status'], failed['detail']) == ('needs_you', 'This task keeps failing.'), failed
        args = dict(**params, revision=failed['revision'], action='retry')
        retried = (await rpc(env, 'projects.board.act', **args))['card']
        assert (retried['title'], retried['body']) == ('Sample summary', body)
        repeated = await env['owner'].dispatch(dict(id=9, method='projects.board.act', params=args))
        assert repeated['error']['data']['reason'] == 'revision_conflict'
        await async_wait_until(lambda: not env['authority']._board_jobs and not store.admissions.list(session_id=sid),
                               what='explicit retry settled')
        assert len(store.admissions.list(session_id=sid, pending_only=False)) == 3
    run(go(), env)


def test_triage_with_a_picked_model_runs_that_model_without_routing(env):
    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        params = dict(project_id=pid, id='picked')
        card = (await rpc(env, 'projects.board.save', **params, body='Summarize the synthetic sample'))['card']
        half = await env['owner'].dispatch(dict(id=3, method='projects.board.act', params=dict(
            **params, revision=card['revision'], action='triage', model='claude-haiku-5-5')))
        assert half['error']['data']['reason'] == 'invalid_params'
        await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='triage',
                  model='claude-haiku-5-5', provider='claude-1')
        await async_wait_until(lambda: not env['authority']._board_jobs, what='board admitted work')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert card['session_id'] and card['model'] == 'claude-haiku-5-5', card
        assert env['fake'].calls['route'] == 0
        snapshot = await rpc(env, 'session.resume', session_id=card['session_id'])
        assert snapshot['info']['model'] == 'claude-haiku-5-5'
    run(go(), env)


def test_sidebar_sessions_follow_membership_and_historical_sessions_stay_out(env):
    from gateway.project_board_sessions import project_guidance
    from gateway.session_local import create_local_session

    async def go():
        authority, owner = env['authority'], env['owner']
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic repo')
            other = projects_db.create_project(db, name='Other project')
        global_settings = await rpc(env, 'projects.board.settings')
        assert global_settings == dict(open_prs=True, repo='', base_branch='', pr_mode='inherit', quick_check='')
        await rpc(env, 'projects.board.configure', project_id=pid, repo='example/synthetic', base_branch='beta')
        # A pre-feature creation receipt, even with explicit project membership and later prompts.
        old = create_local_session(authority, owner.actor, {
            'source': 'gui', 'request_id': 'old', 'project_id': pid})
        await rpc(env, 'session.resume', session_id=old.session_id)
        await submit(env, old.session_id, 'Existing chat', 'old-follow-up')
        sid = await create(env, 'sidebar', project_id=pid)
        await submit(env, sid, 'Use the synthetic data', 'ordinary')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert (card['session_id'], card['body']) == (sid, 'Use the synthetic data')
        assert 'open a pull request' in project_guidance(authority, sid)
        assert project_board.BOARD_GUIDANCE in project_guidance(authority, sid)
        # A project chat with no card is told the repo policy only.
        assert project_board.BOARD_GUIDANCE not in project_guidance(authority, old.session_id)
        await rpc(env, 'projects.board.configure', open_prs=False)
        assert 'edit directly' in project_guidance(authority, sid)
        await rpc(env, 'projects.board.configure', project_id=pid, pr_mode='on')
        assert 'Explicit user instructions take precedence' in project_guidance(authority, sid)
        assert 'open a pull request' in project_guidance(authority, sid)
        await rpc(env, 'projects.board.configure', project_id=pid, pr_mode='off')
        assert 'edit directly' in project_guidance(authority, sid)
        reset = await rpc(env, 'projects.board.configure', project_id=pid, repo='', base_branch='', pr_mode='inherit')
        assert reset == dict(open_prs=False, repo='', base_branch='', pr_mode='inherit', quick_check='')
        # No repository, no pull request policy; a board task still learns how its card settles.
        assert project_guidance(authority, sid) == project_board.BOARD_GUIDANCE
        await rpc(env, 'session.set_project', session_id=sid, project_id=other)
        assert (await rpc(env, 'projects.board.list', project_id=pid))['cards'] == []
        moved, = (await rpc(env, 'projects.board.list', project_id=other))['cards']
        assert moved['id'] == card['id'] and project_guidance(authority, sid) == project_board.BOARD_GUIDANCE
        await rpc(env, 'session.set_project', session_id=sid, project_id=None)
        assert (await rpc(env, 'projects.board.list', project_id=other))['cards'] == []
    run(go(), env)


def test_quick_check_round_trips_and_is_only_ever_text_for_the_agent(env, tmp_path):
    from gateway.project_board_sessions import project_guidance

    checkout = tmp_path / 'checkout'
    (checkout / 'scripts').mkdir(parents=True)
    ran = tmp_path / 'ran'

    async def go():
        authority = env['authority']
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Checked repo', primary_path=str(checkout))
        sid = await create(env, 'quick', project_id=pid)
        await submit(env, sid, 'Fix the flaky header', 'quick-1')
        await rpc(env, 'projects.board.configure', project_id=pid, repo='example/checked', base_branch='beta',
                  pr_mode='on')
        # Nothing set and nothing detected: the narrowest check, and heavier work only on request.
        policy = project_guidance(authority, sid)
        assert 'the narrowest check that covers the files you changed' in policy
        assert 'only when the user asks' in policy
        # The repository's own scripts/quick-check is detected.
        (checkout / 'scripts' / 'quick-check').write_text('#!/bin/sh\n')
        assert 'run the quick check (`scripts/quick-check`)' in project_guidance(authority, sid)
        # The project's setting wins, round-trips, and is never run by the gateway.
        command = f'touch {ran} && just lint'
        saved = await rpc(env, 'projects.board.configure', project_id=pid, quick_check=command)
        assert saved['quick_check'] == command
        assert (await rpc(env, 'projects.board.settings', project_id=pid))['quick_check'] == command
        assert f'run the quick check (`{command}`)' in project_guidance(authority, sid)
        assert 'scripts/quick-check' not in project_guidance(authority, sid)
        assert not ran.exists()
        for bad in ('just lint\nrm -rf ~', 'lint\r', 'a\u2028b', 'lint\u202e', 'x' * 201, ' padded'):
            refused = await env['owner'].dispatch(dict(id=3, method='projects.board.configure',
                                                       params={'project_id': pid, 'quick_check': bad}))
            assert refused['error']['data']['reason'] == 'invalid_params', bad
        assert (await rpc(env, 'projects.board.settings', project_id=pid))['quick_check'] == command
        # Pull requests off: no quick check policy at all.
        await rpc(env, 'projects.board.configure', project_id=pid, pr_mode='off')
        assert 'quick check' not in project_guidance(authority, sid).split(project_board.BOARD_GUIDANCE)[0]
        cleared = await rpc(env, 'projects.board.configure', project_id=pid, quick_check='', pr_mode='on')
        assert cleared['quick_check'] == ''
        assert 'run the quick check (`scripts/quick-check`)' in project_guidance(authority, sid)
    run(go(), env)


def test_shelve_during_routing_never_admits_the_old_draft(env):

    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        params = dict(project_id=pid, id='race')
        card = (await rpc(env, 'projects.board.save', **params, body='Initial task'))['card']
        env['fake'].hang = True
        await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='triage')
        await async_wait_until(lambda: env['fake'].calls['route'] == 1, what='routing started')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert card['status'] == 'triage'
        shelved = (await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='shelve'))['card']
        await rpc(env, 'projects.board.save', **params, revision=shelved['revision'], body='Unsent revised task')
        env['fake'].released.set()
        await async_wait_until(lambda: not env['authority']._board_jobs, what='routing stopped')
        assert not env['authority'].persistence.admissions.list(session_id=card['session_id'], pending_only=False)
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert (card['body'], card['status']) == ('Unsent revised task', 'todo')
        sid = card['session_id']
        record = env['authority'].persistence.sessions.get(sid)
        await rpc(env, 'session.mutate', session_id=sid, request_id='delete', operation='delete', payload={},
                  expected_revision=record.runtime_revision, expected_generation=record.runtime_generation)
        draft, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert (draft['id'], draft['body'], draft['session_id']) == (card['id'], 'Unsent revised task', None)
    run(go(), env)


@pytest.mark.asyncio
async def test_remote_profile_grant_scopes_drafts_and_settings(tmp_path, monkeypatch):
    import os
    from gateway.session_authorities import SessionAuthorities
    from gateway.session_authority import SessionAuthority
    from persistence_assembly import open_persistence, profile_scope

    root = tmp_path / 'root'
    ops = root / 'profiles' / 'ops'
    ops.mkdir(parents=True)
    monkeypatch.setenv('HERMES_HOME', str(root))
    monkeypatch.setattr('hermes_constants.get_default_hermes_root', lambda: root)
    registry = SessionAuthorities(root, multiplexed=True)
    runner = SimpleNamespace(_draining=False, config=SimpleNamespace(multiplex_profiles=True), session_authorities=registry)
    with open_persistence(profile_scope(home=root)) as main, open_persistence(profile_scope(home=ops)) as secondary:
        for home, store, name in ((root, main, 'default'), (ops, secondary, 'ops')):
            authority = SessionAuthority(runner, profile_id=str(home), instance_id='local', persistence=store,
                                         epoch=store.runtime.begin_epoch(instance_id='local'))
            registry.add(home, authority, name=name)
        with projects_db.connect_closing(ops / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Ops')
        transport = SimpleNamespace(write=lambda frame: None)
        host = AuthorityConnection(registry.launch, transport, {'user_id': 'operator', 'profile_scope': 'host'})
        restricted = AuthorityConnection(registry.launch, transport, {'user_id': 'operator'})
        worker = AuthorityConnection(registry.launch, transport, {'user_id': 'worker', 'capabilities': ['worker:adopt']})
        try:
            params = dict(project_id=pid, profile='ops', id='private', body='Unsent in this profile')
            result = await host.dispatch(dict(id=1, method='projects.board.save', params=params))
            assert result['result']['card']['body'] == params['body']
            cfg = await host.dispatch(dict(id=2, method='projects.board.configure', params={'profile': 'ops', 'open_prs': False}))
            assert cfg['result']['open_prs'] is False
            cfg = await host.dispatch(dict(id=3, method='projects.board.settings', params={}))
            assert cfg['result']['open_prs'] is True
            for peer, query, reason in ((restricted, {'project_id': pid, 'profile': 'ops'}, 'profile_mismatch'),
                                        (host, {'project_id': pid}, 'not_found'),
                                        (worker, {'project_id': pid}, 'permission_denied')):
                denied = await peer.dispatch(dict(id=4, method='projects.board.list', params=query))
                assert denied['error']['data']['reason'] == reason
            assert os.environ['HERMES_HOME'] == str(root)
        finally:
            await host.close()
            await restricted.close()
            await worker.close()


@pytest.mark.parametrize('native', [True, False], ids=['local', 'remote'])
def test_runtime_describes_board_on_both_connections(env, native):
    from tui_gateway.ws import _authority_connection

    async def go():
        authority = env['authority']
        identity = {'user_id': 'human'}
        if native:
            identity['native_bootstrap'] = True
            ws = SimpleNamespace(app=SimpleNamespace(state=SimpleNamespace(session_authority=authority)))
        else:
            ws = SimpleNamespace(scope={'hermes.session_authority': authority})
        peer = _authority_connection(ws, SimpleNamespace(desktop_local=native), identity, operator=native)
        try:
            described = await peer.dispatch(dict(id=1, method='runtime.describe', params={}))
            assert 'project-board-v1' in described['result']['capabilities']
            settings = await peer.dispatch(dict(id=2, method='projects.board.settings', params={}))
            assert settings['result']['open_prs']
        finally:
            await peer.close()
    run(go(), env)


@pytest.mark.parametrize('state', ['merged', 'closed'])
def test_regular_admission_retires_terminal_pr_and_exposes_failure(env, monkeypatch, state):

    async def go():
        path = env['home'] / 'projects.db'
        with projects_db.connect_closing(path) as db:
            pid = projects_db.create_project(db, name='Follow-ups')
        sid = await create(env, project_id=pid)
        await submit(env, sid, 'First task', 'first')
        link = dict(number=7, repo='example/test', url='https://github.com/example/test/pull/7',
                    base='beta', head_sha='a' * 40, mergeable=False, detail=state)
        with projects_db.connect_closing(path) as db:
            project_board.configure(db, pid, {'repo': link['repo']})
            project_board.update(db, project_board.get(db, pid, sid), pr=json.dumps(link),
                                 status='done' if state == 'merged' else 'needs_you')
            db.commit()
        monkeypatch.setattr(project_pull_request, 'inspect', lambda *args: (link.copy(), state.upper()))
        # Replaying the original admission must leave its PR in place.
        await submit(env, sid, 'First task', 'first')
        with projects_db.connect_closing(path) as db:
            assert json.loads(project_board.get(db, pid, sid)['pr']) == link
        replayed, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        # A turn that broke is its Project Manager's to pick up, so the person is not flagged.
        assert replayed['status'] == 'running' and replayed['detail'] != state and replayed['pr'] == link
        await submit(env, sid, 'Next task', 'second')
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert card['status'] == 'running' and card['detail'] != state and card['pr'] is None, card
        next_pr = dict(link, number=8, url='https://github.com/example/test/pull/8', detail='open, clean')
        monkeypatch.setattr(project_pull_request, 'inspect', lambda *args: (next_pr.copy(), 'OPEN'))
        with projects_db.connect_closing(path) as db:
            assert project_board.link_pull_request(db, pid, sid, 8) == next_pr
    run(go(), env)


def test_retriage_after_interrupted_stop_replaces_only_the_queued_board_input(env, monkeypatch):

    async def go():
        authority = env['authority']
        ledger = authority.persistence.admissions
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Resume Stop')
        args = dict(project_id=pid, id='draft')
        card = (await rpc(env, 'projects.board.save', **args, body='Old draft'))['card']
        # Park the executor so Stop finds both the routed board input and a human follow-up queued.
        with monkeypatch.context() as parked:
            parked.setattr(authority, '_schedule', lambda ref: None)
            await rpc(env, 'projects.board.act', **args, revision=card['revision'], action='triage')
            await async_wait_until(lambda: not authority._board_jobs, what='board input admitted')
            card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
            sid = card['session_id']
            await rpc(env, 'session.resume', session_id=sid)
            await rpc(env, 'prompt.submit', session_id=sid, input_id='project-user', text='Keep this follow-up', queued=True)
            old, user = ledger.list(session_id=sid)
            async def interrupted(*args):
                raise RuntimeError('simulated shutdown before cancellation')
            parked.setattr(authority, 'cancel_queued', interrupted)
            with pytest.raises(RuntimeError, match='simulated shutdown'):
                await env['owner'].dispatch(dict(id=2, method='projects.board.act',
                    params=dict(**args, action='shelve', revision=card['revision'])))
            todo, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
            assert todo['status'] == 'todo'
            assert [a.status for a in ledger.list(session_id=sid)] == ['queued', 'queued']
            edited = (await rpc(env, 'projects.board.save', **args, revision=todo['revision'], body='Edited draft'))['card']
        await rpc(env, 'projects.board.act', **args, revision=edited['revision'], action='triage')
        await async_wait_until(lambda: not authority._board_jobs and not ledger.list(session_id=sid),
                               what='replacement and preserved follow-up settled')
        history = ledger.list(session_id=sid, pending_only=False)
        assert [(a.request_id, a.outcome) for a in history[:2]] == [(old.request_id, 'cancelled'), (user.request_id, 'failed')]
        assert len(history) == 3 and history[2].payload['text'].endswith('Edited draft')
    run(go(), env)


def test_board_chat_accepts_new_input_after_owner_restart(env, monkeypatch):
    from gateway import session_unattended_unknown
    from gateway.session_authority import initialize_session_authority
    from tests.fixtures.storage_seed import seed_messages

    async def go():
        previous = env['authority']
        ledger = previous.persistence.admissions
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Restart fixture')
        sid = await create(env, project_id=pid)
        # Creating a project chat already links its session to a board card.
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, sid), status='running')
        # Admit via the client RPC so a replay has the same canonical payload as the first send.
        with monkeypatch.context() as parked:
            parked.setattr(previous, '_schedule', lambda ref: None)
            first = await rpc(env, 'prompt.submit', session_id=sid, text='lost', input_id='lost')
            await rpc(env, 'prompt.submit', session_id=sid, text='follower', input_id='follower')
        # Leave a durable claim and its user row as a hard kill would.
        lost = ledger.claim(epoch=previous.epoch, session_id=sid)
        assert lost.admission_id == first['admission_id']
        # A command with no recorded result is not safe to run again, so recovery leaves it for review.
        seed_messages(previous.persistence, sid, {'role': 'user', 'content': 'lost'},
                      {'role': 'assistant', 'content': '', 'tool_calls': [
                          {'id': 'push', 'type': 'function',
                           'function': {'name': 'terminal', 'arguments': '{"command": "git push"}'}}]})
        await env['owner'].close()
        # A cold owner reopens the same durable data with a fresh adapter registry.
        restarted = _runner(env['store'])
        authority = await initialize_session_authority(restarted, profile_id=previous.profile_id,
                                                       instance_id='board-restarted', persistence=previous.persistence)
        env['authority'] = authority
        env['owner'] = AuthorityConnection(authority, object(), {'user_id': 'human'})
        executed = []

        async def execute(_authority, _ref, row):
            executed.append(row['request_id'])
            return 'Synthetic reply'

        monkeypatch.setattr('gateway.session_finite.execute_finite_admission', execute)
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert card['session_id'] == sid
        snapshot = await rpc(env, 'session.resume', session_id=card['session_id'], include_inventory=False)
        assert [row['status'] for row in snapshot['pending']] == ['unknown', 'queued']
        refused, release = asyncio.Event(), asyncio.Event()
        settle_unattended = session_unattended_unknown.settle_unattended_unknown

        async def park_after_refusal(owner, ref):
            settled = await settle_unattended(owner, ref)
            refused.set()
            await release.wait()
            return settled

        monkeypatch.setattr(session_unattended_unknown, 'settle_unattended_unknown', park_after_refusal)
        try:
            replay = await rpc(env, 'prompt.submit', session_id=sid, text='lost', input_id='lost')
            assert (replay['admission_id'], replay['status']) == (lost.admission_id, 'unknown')
            await asyncio.wait_for(refused.wait(), timeout=15)
            # The fresh send schedules work while the drain still owns its stale refusal.
            await rpc(env, 'prompt.submit', session_id=sid, text='New board message', input_id='fresh')
            settled = ledger.get(admission_id=lost.admission_id)
            assert (settled.status, settled.outcome) == ('terminal', 'interrupted')
        finally:
            release.set()
        await async_wait_until(lambda: not ledger.list(session_id=sid), what='board chat FIFO settled')
        assert executed == ['follower', 'fresh']
        snapshot = await rpc(env, 'session.resume', session_id=sid, display_projection=True)
        assert any('This turn was interrupted when Hermes restarted.' in row['text']
                   for row in snapshot['display_messages'])
    run(go(), env)


async def _linked_chat(env):

    path = env['home'] / 'projects.db'
    with projects_db.connect_closing(path) as db:
        pid = projects_db.create_project(db, name='Configured repo')
        project_board.configure(db, pid, {'repo': 'example/test', 'base_branch': 'beta'})
    sid = await create(env, project_id=pid)
    link = dict(number=7, repo='example/test', url='https://github.com/example/test/pull/7',
                base='beta', head_sha='a' * 40, mergeable=True, detail='open, clean')
    with projects_db.connect_closing(path) as db:
        row = project_board.update(db, project_board.get(db, pid, sid), status='pr_open', pr=json.dumps(link))
        db.commit()
    return pid, sid, row['revision'], link


@pytest.mark.parametrize('outcome', ['confirmed', 'retargeted', 'delayed'])
def test_confirmed_merge_allows_other_saves_and_verifies_destination(env, monkeypatch, outcome):

    async def go():
        pid, sid, revision, link = await _linked_chat(env)
        entered, release = threading.Event(), threading.Event()
        writes = []
        delayed = outcome == 'delayed'
        actual_base = 'beta' if outcome == 'confirmed' else 'other'

        def github(method, path, payload):
            assert (method, path) == ('PUT', '/repos/example/test/pulls/7/merge')
            writes.append(payload)
            entered.set()
            assert release.wait(15)
            return {'merged': True}

        def inspect(*args):
            if not writes:
                return dict(link), 'OPEN'
            if delayed:
                return dict(link), 'OPEN'  # the write was accepted before the read replica caught up
            return dict(link, base=actual_base, mergeable=False, detail='merged, clean'), 'MERGED'

        monkeypatch.setattr(project_pull_request, '_request', github)
        monkeypatch.setattr(project_pull_request, 'inspect', inspect)
        owner = AuthorityConnection(env['authority'], object(), {'user_id': 'human'}, operator=True)
        params = dict(project_id=pid, id=sid, revision=revision, action='merge',
                      expected_base='beta', expected_head_sha=link['head_sha'])
        async def confirmed():
            return await owner.dispatch(dict(id=1, method='projects.board.act', params=params))

        first = asyncio.create_task(confirmed())
        second = None
        try:
            await async_wait_until(entered.is_set, what='merge PUT in progress')
            second = asyncio.create_task(confirmed())
            saved = await rpc(env, 'projects.board.save', project_id=pid, id='new', body='Another card')
            assert saved['card']['status'] == 'todo'
            listed = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
            assert {c['id'] for c in listed} == {sid, 'new'}
        finally:
            release.set()
            result = await first
            repeated = await second if second else None
            await owner.close()
        assert writes == [{'sha': link['head_sha']}]
        assert repeated['error']['data']['reason'] == 'revision_conflict'
        if outcome == 'delayed':
            assert result['error']['data']['reason'] == 'github_unavailable'
            delayed = False
        elif outcome == 'retargeted':
            error = result['error']['data']
            assert 'other' in error['detail'] and 'beta' in error['detail']
        else:
            assert result['result']['card']['status'] == 'done'

        async def verified():
            card = next(c for c in (await rpc(env, 'projects.board.list', project_id=pid))['cards'] if c['id'] == sid)
            assert not card['pr']['mergeable']
            return card if card['status'] == 'done' else None
        merged = await async_wait_until(verified, what='merged destination verified')
        assert merged['pr']['base'] == actual_base and len(writes) == 1
        if actual_base != 'beta':
            assert 'other' in merged['detail'] and 'beta' in merged['detail']
    run(go(), env)


def test_board_lists_coalesce_slow_inspections_and_back_off_after_error(env, monkeypatch):
    from gateway import project_board_inspections

    async def go():
        pid, sid, _, link = await _linked_chat(env)
        calls = []
        release = threading.Event()
        clock = 0

        def inspect(*args):
            calls.append(args)
            assert release.wait(15)
            if len(calls) == 2:
                raise OSError('offline')
            return dict(link, detail=f'open, inspection {len(calls)}'), 'OPEN'

        monkeypatch.setattr(project_pull_request, 'inspect', inspect)
        monkeypatch.setattr(project_board_inspections, 'monotonic', lambda: clock)

        async def card():
            current, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
            return current

        async def shows(detail):
            current = await card()
            return current if current['detail'] == detail else None

        try:
            first = await card()
            await async_wait_until(lambda: calls, what='background inspection started')
            again = await asyncio.gather(*(card() for _ in range(4)))
            assert all(c == first for c in again) and first['id'] == sid and first['pr'] == link
            assert len(calls) == 1
        finally:
            release.set()
        await async_wait_until(lambda: shows('open, inspection 1'), what='first observation visible')
        clock += project_board_inspections.TTL - 1
        assert (await card())['pr']['mergeable'] and len(calls) == 1
        clock += 1
        unavailable = await async_wait_until(lambda: shows('GitHub status unavailable'), what='inspection error visible')
        assert unavailable['status'] == 'pr_open' and not unavailable['pr']['mergeable']
        clock += project_board_inspections.ERROR_BACKOFF - 1
        assert await card() == unavailable and len(calls) == 2
        clock += 1
        recovered = await async_wait_until(lambda: shows('open, inspection 3'), what='GitHub recovered')
        assert recovered['status'] == 'pr_open' and recovered['pr']['mergeable'] and len(calls) == 3
    run(go(), env)


@pytest.mark.asyncio
async def test_background_inspections_bound_work_and_credentials_per_profile(tmp_path, monkeypatch):
    from gateway import project_board_inspections as inspections
    from hermes_constants import get_hermes_home

    root = tmp_path / 'launch'
    ops = root / 'profiles' / 'ops'
    ops.mkdir(parents=True)
    monkeypatch.setenv('HERMES_HOME', str(root))
    runner = SimpleNamespace(config=SimpleNamespace(multiplex_profiles=True))
    calls = []
    release = threading.Event()

    def inspect(repo, number, base):
        calls.append((get_hermes_home(), number, project_pull_request.github._env_token()))
        assert release.wait(15)
        return {'detail': 'open'}, 'OPEN'

    monkeypatch.setattr(project_pull_request, 'inspect', inspect)
    authorities = []
    for home in (root, ops):
        (home / '.env').write_text(f'GH_TOKEN=test-{home.name}\n')
        authorities.append(SimpleNamespace(profile_id=str(home), runner=runner))
    count = inspections._MAX_CONCURRENT
    def observe(authority, number):
        return inspections.observe(authority, {'repo': 'example/test', 'number': number}, 'beta')
    try:
        for _ in range(2):
            for number in range(count + 1):
                observe(authorities[0], number + 1)
            observe(authorities[1], 1)
        await async_wait_until(lambda: len(calls) >= count + 1, what='both profiles can inspect independently')
        assert len([c for c in calls if c[0] == root]) == count
        assert (ops, 1, 'test-ops') in calls
    finally:
        release.set()
    await async_wait_until(lambda: all(observe(authorities[0], n + 1) for n in range(count + 1))
                           and observe(authorities[1], 1), what='queued observations published')
    assert sorted((n, token) for home, n, token in calls if home == root) == [
        (n, 'test-launch') for n in range(1, count + 2)]
    assert get_hermes_home() == root


def test_reconfiguring_base_during_merge_preflight_refuses_the_write(env, monkeypatch):

    async def go():
        pid, sid, revision, link = await _linked_chat(env)
        entered, release = threading.Event(), threading.Event()

        def inspect(*args):
            entered.set()
            assert release.wait(15)
            return dict(link), 'OPEN'

        monkeypatch.setattr(project_pull_request, 'inspect', inspect)
        monkeypatch.setattr(project_pull_request, '_request', lambda *args: pytest.fail('unexpected merge PUT'))
        owner = AuthorityConnection(env['authority'], object(), {'user_id': 'human'}, operator=True)
        params = dict(project_id=pid, id=sid, revision=revision, action='merge',
                      expected_base='beta', expected_head_sha=link['head_sha'])
        merge = asyncio.create_task(owner.dispatch(dict(id=1, method='projects.board.act', params=params)))
        try:
            await async_wait_until(entered.is_set, what='merge preflight started')
            config = await rpc(env, 'projects.board.configure', project_id=pid, base_branch='new-base')
            assert config['base_branch'] == 'new-base'
        finally:
            release.set()
            reply = await merge
            await owner.close()
        assert reply['error']['data']['reason'] == 'revision_conflict'
    run(go(), env)


def test_follow_up_can_link_after_external_close_between_polls(env, monkeypatch):

    async def go():
        pid, sid, _, old = await _linked_chat(env)
        await submit(env, sid, 'Follow-up before next board poll', 'new-turn')
        new = dict(old, number=8, url='https://github.com/example/test/pull/8')
        state = 'OPEN'
        def inspect(repo, number, base):
            return (old, state) if number == 7 else (new, 'OPEN')
        monkeypatch.setattr(project_pull_request, 'inspect', inspect)
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            with pytest.raises(ValueError, match='already has a linked'):
                project_board.link_pull_request(db, pid, sid, 8)
            state = 'CLOSED'
            assert project_board.link_pull_request(db, pid, sid, 8) == new
            assert project_board.card(project_board.get(db, pid, sid))['pr'] == new
    run(go(), env)


def test_a_to_do_cards_files_reach_its_chat_when_it_starts(env, monkeypatch):
    import base64
    from gateway import project_board_files

    png = base64.b64encode(b'\x89PNG\r\n\x1a\n' + bytes(64)).decode()
    notes = base64.b64encode(b'synthetic notes\n').decode()
    submitted = []
    real_submit = env['authority'].submit

    async def record(actor, submission, **kwargs):
        submitted.append(submission.payload)
        return await real_submit(actor, submission, **kwargs)

    monkeypatch.setattr(env['authority'], 'submit', record)

    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        params = dict(project_id=pid, id='item')
        await rpc(env, 'projects.board.save', **params, body='Describe the synthetic image')
        await rpc(env, 'projects.board.attach', **params, name='shot.png', content_base64=png)
        await rpc(env, 'projects.board.attach', **params, name='extra.png', content_base64=png)
        card = (await rpc(env, 'projects.board.attach', **params, name='notes.txt', content_base64=notes))['card']
        assert [(a['name'], a['kind']) for a in card['attachments']] == [
            ('shot.png', 'image'), ('extra.png', 'image'), ('notes.txt', 'file')]
        extra = card['attachments'][1]['id']
        card = (await rpc(env, 'projects.board.detach', **params, attachment_id=extra))['card']
        assert [a['name'] for a in card['attachments']] == ['shot.png', 'notes.txt']
        root = project_board_files.directory(env['authority'])
        assert len(list(root.iterdir())) == 2
        await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='triage')
        await async_wait_until(lambda: not env['authority']._board_jobs, what='board admitted work')
        payload, = submitted
        assert 'Describe the synthetic image' in payload['text']
        assert '@file:' in payload['text'] and 'notes.txt' in payload['text']
        image, = payload['attachments']
        assert image['mime'] == 'image/png'
        # The chat holds its own copies; the card's are gone.
        assert list(root.iterdir()) == []
        card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        assert card['attachments'] == []
    run(go(), env)


def test_deleting_a_to_do_card_removes_its_files_and_started_cards_refuse_files(env):
    import base64
    from gateway import project_board_files

    notes = base64.b64encode(b'synthetic').decode()

    async def go():
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic project')
        for cid in ('plain', 'started'):
            await rpc(env, 'projects.board.save', project_id=pid, id=cid, body=f'Task {cid}')
        await rpc(env, 'projects.board.attach', project_id=pid, id='plain', name='a.txt', content_base64=notes)
        root = project_board_files.directory(env['authority'])
        assert len(list(root.iterdir())) == 1
        assert await rpc(env, 'projects.board.delete', project_id=pid, id='plain') == {'deleted': True}
        assert list(root.iterdir()) == []
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, 'started'), status='needs_you')
        refused = await env['owner'].dispatch(dict(id=9, method='projects.board.attach', params=dict(
            project_id=pid, id='started', name='a.txt', content_base64=notes)))
        assert refused['error']['data']['reason'] == 'invalid_params'
        empty = await env['owner'].dispatch(dict(id=10, method='projects.board.attach', params=dict(
            project_id=pid, id='plain', name='a.txt', content_base64='')))
        assert 'error' in empty
    run(go(), env)
