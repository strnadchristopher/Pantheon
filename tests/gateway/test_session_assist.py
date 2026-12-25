"""Desktop session assists through the canonical gateway: Auto routing, projects, enhancement, read state.

Every test drives the real ``AuthorityConnection.dispatch`` against an isolated home with a fake helper
model (``agent.helper_model.set_backend``); no subscription is contacted.
"""
import asyncio
import json
import threading
import time

import pytest

from agent import auto_route, helper_model, prompt_enhancer
from gateway import session_assist
from gateway.session_persistence import authority_persistence
from hermes_cli import fork_subscriptions as subscriptions
from hermes_cli import projects_db as pdb
from hermes_cli import session_assist_db as assist
from tests.fixtures.storage_seed import seed_session
from tests.gateway.test_fork_subscriptions import quota_snapshot, rank_quota
from tests.gateway.test_session_create_tier_cwd import _owner
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')

CATALOG = {'claude-max': ['claude-opus-5-5', 'claude-sonnet-5-5', 'claude-fable-5-2', 'claude-haiku-5-5'],
           'claude-1': ['claude-opus-5-5', 'claude-sonnet-5-5', 'claude-haiku-5-5'],
           'fork-openai': ['gpt-6.2-sol', 'gpt-6.2-astra', 'gpt-6-luna']}


class FakeHelper:
    """Answers the router and the enhancer from per-test settings and counts the calls."""

    def __init__(self):
        self.route = {'tier': 'everyday', 'reason': 'Scoped work', 'project': {'match': 'none', 'name': ''}}
        self.enhance = {'keep': True}
        self.hang = False  # a helper that never answers: blocks until teardown releases it
        self.released = threading.Event()
        self.fail = False
        self.calls = {'route': 0, 'enhance': 0}

    def __call__(self, route, model, config, messages, max_tokens):
        kind = 'enhance' if messages[0]['content'] == prompt_enhancer.SYSTEM_PROMPT else 'route'
        self.calls[kind] += 1
        if self.hang:
            self.released.wait(timeout=60)
        if self.fail:
            raise RuntimeError('helper down')
        return json.dumps(self.route if kind == 'route' else self.enhance)


@pytest.fixture
def env(tmp_path, monkeypatch):
    for key in subscriptions.CLAUDE_SEATS:
        (tmp_path / key).mkdir()
    config = {'fork_subscriptions': {'enabled': True, 'accounts': {
        key: {'directory': str(tmp_path / key), 'identity_sha256': subscriptions.identity_hash(key)}
        for key in subscriptions.CLAUDE_SEATS}}, 'model': {'default': 'profile-model', 'provider': 'openai'}}
    monkeypatch.setattr(subscriptions, 'summary', lambda *a, **k: quota_snapshot(20, 40, max_used=10))
    monkeypatch.setattr(subscriptions, 'auto_pick', rank_quota)
    monkeypatch.setattr(subscriptions, 'pinned_runtime', lambda provider, cfg, model: {
        'provider': subscriptions.DIRECTSDK, 'requested_provider': provider, 'api_mode': 'chat_completions',
        'base_url': 'process://claude', 'api_key': 'selector'})
    monkeypatch.setattr(helper_model, '_catalog_models', lambda config, block=True: CATALOG)
    monkeypatch.setattr(auto_route, 'dev_repos', lambda config, cached=(), limit=200: ['Gimme', 'hermes-agent'])
    fake = FakeHelper()
    helper_model.set_backend(fake)
    home = tmp_path / 'home'
    store, runner, authority, owner = _owner(home, monkeypatch, config)

    def resolve(**kwargs):
        raise ValueError('no live route in the test owner')
    runner._resolve_session_agent_runtime = resolve
    runner._set_session_reasoning_override = lambda route, value: None
    ctx = {'owner': owner, 'authority': authority, 'store': store, 'home': home, 'fake': fake}
    yield ctx
    fake.released.set()
    helper_model.set_backend(None)
    store.close_all_db_handles()


def run(coro, env=None):
    async def wrapped():
        try:
            return await asyncio.wait_for(coro, timeout=60)
        finally:
            if env is not None:
                await env['owner'].close()
    return asyncio.run(wrapped())


async def rpc(env, method, **params):
    response = await env['owner'].dispatch({'id': 1, 'method': method, 'params': params})
    assert 'error' not in response, (method, response['error'])
    return response['result']


async def create(env, request_id='c1', **extra):
    return (await rpc(env, 'session.create', request_id=request_id, source='gui', toolsets=[], **extra))['session_id']


async def submit(env, sid, text, input_id, **extra):
    """Submit and return the admitted text, once the turn it started has settled.

    The test owner's turn fails at once (no live route), but it is still ``running`` for a moment
    after admission; a prompt sent then is a follow-up the gateway sends as typed. Waiting here makes
    each test prompt one typed after the previous turn finished, which is what the tests mean."""
    receipt = await rpc(env, 'prompt.submit', session_id=sid, text=text, input_id=input_id, **extra)
    admissions = authority_persistence(env['authority']).admissions
    record = admissions.get(admission_id=receipt['admission_id'])
    await async_wait_until(lambda: not admissions.list(session_id=sid), what=f'{input_id} settled')
    return record.payload['text']


async def rechecks_done():
    """A later prompt's project re-check runs off the submit path; wait for it to finish."""
    await async_wait_until(lambda: not session_assist._RECHECKS, what='project re-checks finished')


def persist_turn(env, sid, user, reply, at=None):
    """What a finished turn leaves in the transcript (the test owner runs no agent)."""
    from persistence.conversation.messages import NewMessage
    at = time.time() if at is None else at
    messages = authority_persistence(env['authority']).messages
    messages.append(sid, NewMessage.from_live({'role': 'user', 'content': user, 'timestamp': at}))
    messages.append(sid, NewMessage.from_live({'role': 'assistant', 'content': reply, 'timestamp': at + 0.5}))


async def info(env, sid):
    return await rpc(env, 'session.info', session_id=sid)


def test_first_prompt_routes_and_pins_and_later_prompts_never_reroute(env):
    async def go():
        sid = await create(env)
        assert (await info(env, sid))['model'] == 'claude-opus-5-5'  # the creation pin opens instantly
        env['fake'].route = {'tier': 'quick', 'reason': 'Quick factual question', 'project': {'match': 'none', 'name': ''}}
        await submit(env, sid, 'what is the capital of Australia?', 'i1')
        first = await info(env, sid)
        assert (first['model'], first['reasoning_effort']) == ('claude-sonnet-5-5', 'medium')
        assert (first['auto_routed'], first['route_tier'], first['route_reason']) == (True, 'quick', 'Quick factual question')
        routed_calls = env['fake'].calls['route']
        env['fake'].route = {'tier': 'frontier', 'reason': 'x', 'project': {'match': 'none', 'name': ''}}
        await submit(env, sid, 'now prove the Riemann hypothesis and refactor the whole repo', 'i2')
        await rechecks_done()
        second = await info(env, sid)
        assert second['model'] == 'claude-sonnet-5-5' and second['route_tier'] == 'quick'
        # Only project re-checks may call the helper after the first prompt; none of them routes.
        assert env['fake'].calls['route'] <= routed_calls + 1
    run(go(), env)


def test_a_manual_pick_wins_over_auto(env):
    async def go():
        sid = await create(env)
        snap = await rpc(env, 'session.resume', session_id=sid)
        await rpc(env, 'session.mutate', session_id=sid, request_id='pick', operation='model',
                  expected_revision=snap['revision'], expected_generation=snap['execution_generation'],
                  payload={'model': 'claude-opus-5-5', 'provider': 'claude-1', 'reasoning': 'high'})
        env['fake'].route = {'tier': 'quick', 'reason': 'Chat', 'project': {'match': 'none', 'name': ''}}
        await submit(env, sid, 'hello there, how are you today?', 'i1')
        after = await info(env, sid)
        assert (after['model'], after['auto_routed']) == ('claude-opus-5-5', False)
        assert assist.get(env['home'], sid)['auto_state'] == 'manual'
    run(go(), env)


def test_a_slow_helper_falls_back_to_the_creation_pin_without_holding_the_turn(env, monkeypatch):
    monkeypatch.setattr(auto_route, 'HELPER_TIMEOUT_S', 0.3)
    env['fake'].hang = True
    env['fake'].route = {'tier': 'quick', 'reason': 'x', 'project': {'match': 'none', 'name': ''}}

    async def go():
        sid = await create(env)
        started = time.monotonic()
        sent = await submit(env, sid, 'please summarise the attached report for me', 'i1')
        assert time.monotonic() - started < 2.0
        assert sent == 'please summarise the attached report for me'
        after = await info(env, sid)
        assert (after['model'], after['auto_routed']) == ('claude-opus-5-5', False)
        assert assist.get(env['home'], sid)['auto_state'] == 'fallback'
    run(go(), env)


def test_project_created_once_from_repo_evidence_and_reused(env):
    env['fake'].route = {'tier': 'everyday', 'reason': 'App feature', 'project': {'match': 'new', 'name': 'gimme'}}

    async def go():
        a = await create(env, 'a')
        sent = await submit(env, a, 'Add a streak badge to the profile screen in Gimme', 'i1')
        assert sent.startswith('<project>\nThis conversation is part of the user\'s Gimme project.')
        assert sent.endswith('Add a streak badge to the profile screen in Gimme')
        persist_turn(env, a, 'Add a streak badge', 'Done.')
        b = await create(env, 'b')
        await submit(env, b, 'Gimme: the onboarding flow crashes on Android 15', 'i2')
        persist_turn(env, b, 'Gimme onboarding crash', 'Fixed.')
        with pdb.connect_closing(env['home'] / 'projects.db') as conn:
            projects = pdb.list_projects(conn)
        assert [(p.name, p.auto_created) for p in projects] == [('Gimme', True)]
        assert projects[0].color in pdb.PALETTE
        rows = {row['session_id']: row for row in (await rpc(env, 'session.list', scope='live', limit=50))['sessions']}
        assert rows[a]['project'] == rows[b]['project'] == projects[0].badge()
        # The block reaches the agent once; the next prompt in the same chat goes as typed.
        assert await submit(env, a, 'also add a share button next to it', 'i3') == 'also add a share button next to it'
    run(go(), env)


def test_direct_project_request_after_helper_budget_and_reuse(env):
    async def go():
        sid = await create(env)
        persist_turn(env, sid, 'Earlier topic', 'Done.')
        assist.update(env['home'], sid, project_checks=assist.PROJECT_CHECK_LIMIT)
        sent = await submit(env, sid, "Hey, let’s work on Silver River!", 'new')
        assert sent.startswith('<project>') and 'Silver River project' in sent
        first = (await info(env, sid))['session_project']
        env['fake'].fail = True
        other = await create(env, 'other')
        await submit(env, other, 'lets work on silver river today', 'reuse')
        assert (await info(env, other))['session_project']['id'] == first['id']
        with pdb.connect_closing(env['home'] / 'projects.db') as db:
            assert len(pdb.list_projects(db)) == 1
    run(go(), env)


def test_project_intent_is_scoped_to_named_work():
    from gateway.project_intent import explicit_name
    facts = dict(repos=['chriscord', 'Gimme'], projects=[dict(name='HouseCall', primary_path='/code/chriscord')])
    assert explicit_name('hey lets work on chriscord today', facts) == 'HouseCall'
    assert explicit_name('can we work on gimme?', facts) == 'Gimme'
    assert explicit_name('create a project named night market', facts) == 'night market'
    assert explicit_name('make a new project called “night market”', facts) == 'night market'
    for text in ['not working on Gimme', 'lets work on this thing', 'work on Gimme and HouseCall',
                 'Can you compare Gimme?', 'work on gimmeSomething', 'work on ../../notes']:
        assert explicit_name(text, facts) is None


@pytest.mark.parametrize('text', [
    'lets work on hermes', "let's work on Hermes Agent today", 'the hermes gateway froze again',
    'the hermes agent keeps dropping my chats'])
def test_a_nickname_files_the_chat_instead_of_creating_a_project(env, text):
    """Folding one project into another: its archived name and nicknames lead to the one that stayed."""
    from hermes_cli import project_places
    named = 'Hermes Agent' if 'agent' in text.lower() else 'Hermes'
    env['fake'].route = {'tier': 'everyday', 'reason': 'Bug', 'project': {'match': 'new', 'name': named}}
    with pdb.connect_closing(env['home'] / 'projects.db') as conn:
        kept = pdb.create_project(conn, name='Pantheon')
        pdb.archive_project(conn, pdb.create_project(conn, name='Hermes', auto_created=True))
        for nickname in ('hermes', 'hermes agent'):
            project_places.add_alias(conn, kept, nickname)
        assert project_places.find(conn, 'hermes')[0][0].id == kept

    async def go():
        sid = await create(env)
        await submit(env, sid, text, 'i1')
        assert (await info(env, sid))['session_project']['id'] == kept
        with pdb.connect_closing(env['home'] / 'projects.db') as conn:
            assert [p.name for p in pdb.list_projects(conn, include_archived=True)] == ['Pantheon', 'Hermes']
    run(go(), env)


def test_a_guessed_project_the_message_never_names_is_not_created(env):
    env['fake'].route = {'tier': 'design', 'reason': 'Polish', 'project': {'match': 'new', 'name': 'Gimme'}}

    async def go():
        sid = await create(env)
        sent = await submit(env, sid, 'make the onboarding screens feel more premium', 'i1')
        assert sent == 'make the onboarding screens feel more premium'
        assert (await info(env, sid))['session_project'] is None
    run(go(), env)


def test_one_off_topics_get_no_project(env):
    env['fake'].route = {'tier': 'quick', 'reason': 'Trivia', 'project': {'match': 'new', 'name': 'Volcanoes'}}

    async def go():
        sid = await create(env)
        await submit(env, sid, 'how hot does lava get on average?', 'i1')
        assert (await info(env, sid))['session_project'] is None
        assert not (env['home'] / 'projects.db').exists() or not pdb.list_projects(pdb.connect(env['home'] / 'projects.db'))
    run(go(), env)


@pytest.mark.parametrize('direct', [True, False], ids=['explicit-name', 'helper-triage'])
def test_home_skips_project_intent_and_keeps_auto_model_routing(env, monkeypatch, direct):
    monkeypatch.setattr('gateway.session_home.host_owner_subject', lambda: env['owner'].actor.subject)
    with pdb.connect_closing(env['home'] / 'projects.db') as conn:
        pid = pdb.create_project(conn, name='Gimme', instructions='Use the project test suite.')
    text = 'create a project named Night Market' if direct else 'the Gimme widget tests are failing'
    env['fake'].route = {'tier': 'quick', 'reason': 'Quick check', 'project': {'match': 'existing', 'name': 'Gimme'}}

    async def go():
        candidate = await create(env)
        home = await rpc(env, 'session.resume', home=True, session_id=candidate)
        sid = home['session_id']
        assert sid == candidate
        assert await submit(env, sid, text, 'home-first') == text
        info_ = await info(env, sid)
        assert info_['session_project'] is None
        assert info_['auto_routed'] and info_['route_tier'] == 'quick'
        with pdb.connect_closing(env['home'] / 'projects.db') as conn:
            assert [project.id for project in pdb.list_projects(conn)] == [pid]

        ordinary = await create(env, 'ordinary-project-chat')
        await submit(env, ordinary, text, 'ordinary-first')
        project = (await info(env, ordinary))['session_project']
        assert project['name'] == ('Night Market' if direct else 'Gimme')
        with pdb.connect_closing(env['home'] / 'projects.db') as conn:
            assert pdb.get_project(conn, pid) is not None
            if direct:
                assert len(pdb.list_projects(conn)) == 2

    run(go(), env)


def test_adopting_project_chat_as_home_detaches_the_board_card(env, monkeypatch):
    monkeypatch.setattr('gateway.session_home.host_owner_subject', lambda: env['owner'].actor.subject)
    with pdb.connect_closing(env['home'] / 'projects.db') as conn:
        pid = pdb.create_project(conn, name='Gimme')

    async def go():
        sid = await create(env, project_id=pid)
        assert (await info(env, sid))['session_project']['id'] == pid
        with pdb.connect_closing(env['home'] / 'projects.db') as conn:
            card = conn.execute('SELECT id FROM project_cards WHERE session_id=?', (sid,)).fetchone()
        assert card is not None

        home = await rpc(env, 'session.resume', home=True, session_id=sid)
        assert home['session_id'] == sid
        assert home['info']['session_project'] is None
        assert authority_persistence(env['authority']).sessions.get(sid).project_id == ''
        with pdb.connect_closing(env['home'] / 'projects.db') as conn:
            assert pdb.get_project(conn, pid) is not None
            detached = conn.execute('SELECT project_id, session_id, status FROM project_cards WHERE id=?', (card[0],)).fetchone()
            assert tuple(detached) == (pid, None, 'todo')

    run(go(), env)


def test_adopting_home_during_enhancement_drops_stale_project_context(env, monkeypatch):
    monkeypatch.setattr('gateway.session_home.host_owner_subject', lambda: env['owner'].actor.subject)
    monkeypatch.setattr(prompt_enhancer, 'ENHANCE_TIMEOUT_S', 30)
    with pdb.connect_closing(env['home'] / 'projects.db') as conn:
        pid = pdb.create_project(conn, name='Gimme', instructions='Use the project test suite.')

    async def go():
        sid = await create(env, project_id=pid)
        env['fake'].hang = True
        env['fake'].enhance = {'prompt': 'Explain this result and how to validate it with the Gimme project test suite.'}
        text = 'Explain this result.'
        pending = asyncio.create_task(submit(env, sid, text, 'adopting-home', enhance=True))
        try:
            await async_wait_until(lambda: env['fake'].calls['enhance'] > 0, what='enhancement started')
            home = await rpc(env, 'session.resume', home=True, session_id=sid)
            assert home['info']['session_project'] is None
        finally:
            env['fake'].released.set()
        assert await pending == text

    run(go(), env)


def test_legacy_compression_parent_cannot_file_an_adopted_home_tip(env, monkeypatch):
    from gateway.session_local_migration import bind_native_transport

    owner, authority = env['owner'], env['authority']
    monkeypatch.setattr('gateway.session_home.host_owner_subject', lambda: owner.actor.subject)
    bind_native_transport(authority, owner.actor, {'provider': 'local', 'profile_id': authority.profile_id,
                                                  'instance_id': authority.instance_id})
    with pdb.connect_closing(env['home'] / 'projects.db') as conn:
        pid = pdb.create_project(conn, name='Gimme')
    store = authority_persistence(authority)
    root = seed_session(store, 'old-desktop-root', 'gui', end_reason='compression')
    tip = seed_session(store, 'old-desktop-tip', 'gui', parent_session_id=root)

    async def go():
        await rpc(env, 'session.set_project', session_id=root, project_id=pid)
        assert store.sessions.get(tip).project_id == pid
        home = await rpc(env, 'session.resume', home=True, session_id=root)
        assert home['session_id'] == tip
        assert store.sessions.get(tip).project_id == ''

        denied = await owner.dispatch({'id': 2, 'method': 'session.set_project', 'params': {
            'session_id': root, 'project_id': pid}})
        assert denied.get('error', {}).get('data', {}).get('reason') == 'invalid_project', denied
        assert store.sessions.get(tip).project_id == ''

    run(go(), env)


def test_a_manual_project_sticks_and_delete_detaches_without_touching_files(env, tmp_path):
    folder = tmp_path / 'notes'
    folder.mkdir()
    (folder / 'keep.txt').write_text('mine')
    with pdb.connect_closing(env['home'] / 'projects.db') as conn:
        mine = pdb.create_project(conn, name='Finances', color='#34c38f', folders=[str(folder)])
        pdb.create_project(conn, name='Gimme', color='#4f9dff')
    env['fake'].route = {'tier': 'everyday', 'reason': 'App', 'project': {'match': 'existing', 'name': 'Gimme'}}

    async def go():
        sid = await create(env)
        set_ = await rpc(env, 'session.set_project', session_id=sid, project_id=mine)
        assert set_['project']['name'] == 'Finances'
        await submit(env, sid, 'work on Gimme release notes please', 'i1')
        persist_turn(env, sid, 'work on Gimme release notes please', 'Sure.')
        await submit(env, sid, 'and the Gimme changelog too', 'i2')
        await rechecks_done()
        assert (await info(env, sid))['session_project']['id'] == mine
        with pdb.connect_closing(env['home'] / 'projects.db') as conn:
            pdb.delete_project(conn, mine)
        rows = (await rpc(env, 'session.list', scope='live', limit=50))['sessions']
        assert next(r for r in rows if r['session_id'] == sid)['project'] is None
        assert (folder / 'keep.txt').read_text() == 'mine'
        # Detaching by hand is also a manual choice detection leaves alone.
        other = await create(env, 'other')
        await rpc(env, 'session.set_project', session_id=other, project_id=None)
        await submit(env, other, 'Gimme widget tests are failing again', 'i3')
        assert (await info(env, other))['session_project'] is None
    run(go(), env)


def test_enhancer_passes_through_rewrites_and_fails_open(env):
    env['fake'].route = {'tier': 'everyday', 'reason': 'Bug', 'project': {'match': 'none', 'name': ''}}

    async def go():
        sid = await create(env)
        events = []
        live = env['authority'].sessions[sid]
        publish = live.event_stream.publish

        def spy(session_id, payload, event_type=None, **kw):
            events.append((event_type, payload))
            return publish(session_id, payload, event_type=event_type, **kw)
        live.event_stream.publish = spy
        env['fake'].enhance = {'keep': True}
        assert await submit(env, sid, 'Please rename `foo_bar` to `fooBar` across src/utils.py', 'i1',
                            enhance=True) == 'Please rename `foo_bar` to `fooBar` across src/utils.py'
        env['fake'].enhance = {'prompt': 'Fix the crash in src/upload.py when the file is empty, and add a test that covers it'}
        sent = await submit(env, sid, 'fix that crash in src/upload.py', 'i2', enhance=True)
        assert sent.startswith('Fix the crash in src/upload.py when the file is empty')
        assert ('prompt.enhanced', {'session_id': sid, 'input_id': 'i2', 'prompt_id': 'i2', 'text': sent,
                                    'original_text': 'fix that crash in src/upload.py'}) in events
        env['fake'].fail = True
        assert await submit(env, sid, 'and then deploy it to staging please', 'i3', enhance=True) == \
            'and then deploy it to staging please'
        calls = env['fake'].calls['enhance']
        assert await submit(env, sid, 'thanks!', 'i4', enhance=True) == 'thanks!'
        assert await submit(env, sid, '/compress', 'i5', enhance=True) == '/compress'
        assert env['fake'].calls['enhance'] == calls  # skipped without a helper call
        assert assist.submission(env['home'], sid, 'i2')['original_text'] == 'fix that crash in src/upload.py'
        # The stored user row is the sent text (the agent's history); resume shows what was typed beside it.
        persist_turn(env, sid, sent, 'Fixed, with a test.')
        snap = await rpc(env, 'session.resume', session_id=sid)
        row = next(m for m in snap['messages'] if m.get('role') == 'user' and (m.get('text') or m.get('content')) == sent)
        assert (row['original_text'], row['enhanced']) == ('fix that crash in src/upload.py', True)
    run(go(), env)


async def clock_passes(mark: float) -> None:
    """Unread compares wall-clock stamps (``last_active > last_read_at``): wait until the clock moves past ``mark``."""
    await async_wait_until(lambda: time.time() > mark, what='the clock to tick')


def test_unread_flips_on_activity_and_clears_on_read(env):
    from persistence.conversation.messages import NewMessage

    async def go():
        sid = await create(env)
        await submit(env, sid, 'start a long research task about solar panels', 'i1')
        persist_turn(env, sid, 'start a long research task about solar panels', 'Starting.', at=time.time() - 5)
        await rpc(env, 'session.read', session_id=sid)
        listing = lambda: rpc(env, 'session.list', scope='live', limit=50)
        assert next(r for r in (await listing())['sessions'] if r['session_id'] == sid)['unread'] is False
        await clock_passes(time.time())  # the new activity must postdate the read watermark
        authority_persistence(env['authority']).messages.append(sid, NewMessage.from_live(
            {'role': 'assistant', 'content': 'Done: here is the report.', 'timestamp': time.time()}))
        assert next(r for r in (await listing())['sessions'] if r['session_id'] == sid)['unread'] is True
        await clock_passes(time.time())  # and the next read's watermark postdates the activity
        assert await rpc(env, 'session.read', session_id=sid) == {'session_id': sid, 'unread': False}
        assert next(r for r in (await listing())['sessions'] if r['session_id'] == sid)['unread'] is False
    run(go(), env)


def test_archive_and_restore_are_served_as_the_sidebar_mutation(env):
    """Desktop's Archive and Restore send ``session.archive``; the canonical gateway serves it (the
    sidecar handler is unreachable for session verbs), at the current revision, open chat or not."""
    async def go():
        sid = await create(env)
        persist_turn(env, sid, 'plan the trip', 'ok')
        archived = lambda: bool(authority_persistence(env['authority']).sessions.get(sid).archived)
        before = (await info(env, sid))['revision']
        assert await rpc(env, 'session.archive', session_id=sid, archived=True) == {'archived': True, 'session_key': sid}
        assert archived() and (await info(env, sid))['revision'] > before
        await rpc(env, 'session.archive', session_id=sid, archived=False)
        assert not archived()
        bad = await env['owner'].dispatch({'id': 2, 'method': 'session.archive',
                                           'params': {'session_id': sid, 'archived': 'yes'}})
        assert 'error' in bad
    run(go(), env)


def test_session_info_carries_the_mutation_fence(env):
    """A row edit on a chat this client has not attached needs only ``session.info`` for its revision."""
    async def go():
        sid = await create(env)
        first = await info(env, sid)
        await rpc(env, 'session.set_project', session_id=sid, project_id=None)
        second = await info(env, sid)
        assert isinstance(first['revision'], int) and second['revision'] > first['revision']
        await rpc(env, 'session.mutate', session_id=sid, request_id='pin', operation='sidebar',
                  expected_revision=second['revision'], payload={'pinned': True})
    run(go(), env)


def test_busy_board_database_does_not_refuse_an_admitted_prompt(monkeypatch):
    """A locked projects.db used to answer "send failed" for a message the gateway had already taken."""
    import sqlite3
    from types import SimpleNamespace

    from gateway import project_board_sessions, session_assist

    def locked(*_args):
        raise sqlite3.OperationalError('database is locked')

    monkeypatch.setattr(project_board_sessions, 'sync_membership', locked)
    session_assist.after_admission(SimpleNamespace(authority=None), SimpleNamespace(session_id='s'), 'hi')
