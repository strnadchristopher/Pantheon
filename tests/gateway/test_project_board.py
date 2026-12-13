"""Native project cards through the authenticated session gateway and disposable profile stores."""
from types import SimpleNamespace

import pytest

from hermes_cli import fork_subscriptions as subscriptions, projects_db
from tests.gateway.test_fork_subscriptions import quota_snapshot
from tests.gateway import test_session_assist as assists
from tests.gateway.test_session_assist import CATALOG, rpc, run

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')


assist_environment = assists.env


@pytest.fixture
def env(assist_environment, monkeypatch):
    monkeypatch.setattr(subscriptions, 'summary', lambda config, **kwargs: subscriptions.QuotaSummary(
        quota_snapshot(20, 40, max_used=10), subscriptions.bindings(config)))
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *args, **kwargs: SimpleNamespace(verified_models=CATALOG))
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


def test_triage_routes_real_chat_and_failure_can_be_shelved_and_retried(env):
    from gateway.session_persistence import authority_persistence
    from tests.waiting import async_wait_until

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
        assert card['status'] == 'needs_you', card
        assert env['fake'].calls['route'] == 1
        assert (await rpc(env, 'session.resume', session_id=sid))['session_id'] == sid
        todo = (await rpc(env, 'projects.board.act', **params, revision=card['revision'], action='shelve'))['card']
        assert (todo['session_id'], todo['body'], todo['status']) == (sid, body, 'todo')
        assert sid not in [r['session_id'] for r in (await rpc(env, 'session.list', scope='stored'))['sessions']]
        reply = await env['owner'].dispatch(dict(id=9, method='prompt.submit',
            params=dict(session_id=sid, input_id='blocked', text='Stay stopped')))
        assert reply['error']['data']['reason'] == 'session_busy'
        await rpc(env, 'projects.board.act', **params, revision=todo['revision'], action='triage')
        await async_wait_until(lambda: not env['authority']._board_jobs and not store.admissions.list(session_id=sid),
                               what='same chat retried')
        assert len(store.admissions.list(session_id=sid, pending_only=False)) == 2
        failed, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
        args = dict(**params, revision=failed['revision'], action='retry')
        await rpc(env, 'projects.board.act', **args)
        repeated = await env['owner'].dispatch(dict(id=9, method='projects.board.act', params=args))
        assert repeated['error']['data']['reason'] == 'revision_conflict'
        await async_wait_until(lambda: not env['authority']._board_jobs and not store.admissions.list(session_id=sid),
                               what='explicit retry settled')
        assert len(store.admissions.list(session_id=sid, pending_only=False)) == 3
    run(go(), env)


def test_sidebar_sessions_follow_membership_and_historical_sessions_stay_out(env):
    from gateway.project_board_sessions import project_guidance
    from gateway.session_local import create_local_session
    from tests.gateway.test_session_assist import create, submit

    async def go():
        authority, owner = env['authority'], env['owner']
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic repo')
            other = projects_db.create_project(db, name='Other project')
        global_settings = await rpc(env, 'projects.board.settings')
        assert global_settings == dict(open_prs=True, repo='', base_branch='', pr_mode='inherit')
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
        await rpc(env, 'projects.board.configure', open_prs=False)
        assert 'edit directly' in project_guidance(authority, sid)
        await rpc(env, 'projects.board.configure', project_id=pid, pr_mode='on')
        assert 'Explicit user instructions take precedence' in project_guidance(authority, sid)
        assert 'open a pull request' in project_guidance(authority, sid)
        await rpc(env, 'projects.board.configure', project_id=pid, pr_mode='off')
        assert 'edit directly' in project_guidance(authority, sid)
        reset = await rpc(env, 'projects.board.configure', project_id=pid, repo='', base_branch='', pr_mode='inherit')
        assert reset == dict(open_prs=False, repo='', base_branch='', pr_mode='inherit')
        assert project_guidance(authority, sid) == ''
        await rpc(env, 'session.set_project', session_id=sid, project_id=other)
        assert (await rpc(env, 'projects.board.list', project_id=pid))['cards'] == []
        moved, = (await rpc(env, 'projects.board.list', project_id=other))['cards']
        assert moved['id'] == card['id'] and project_guidance(authority, sid) == ''
        await rpc(env, 'session.set_project', session_id=sid, project_id=None)
        assert (await rpc(env, 'projects.board.list', project_id=other))['cards'] == []
    run(go(), env)


def test_shelve_during_routing_never_admits_the_old_draft(env):
    from tests.waiting import async_wait_until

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
    from gateway.session_controls import AuthorityConnection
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
