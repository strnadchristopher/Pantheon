"""Delegated thread routing at the canonical session creation boundary."""
import asyncio
from dataclasses import replace
import json
from threading import Event
from types import SimpleNamespace

import pytest

from agent.error_classifier import FailoverReason
from agent.seat_failover import try_seat_failover
from gateway import project_board_sessions, session_assist
from gateway.run import _profile_runtime_scope
from gateway.session_mutations import retire_live_sessions
from gateway.session_subscriptions import THREAD_ROUTE
from gateway.run_turn_prepare import _resolve_policy_agent_runtime
from gateway.session_worker_construct import route_runtime, worker_route
from hermes_cli import fork_subscriptions as subscriptions, seat_capability, session_assist_db
from persistence.authority.bindings import local_session_id
from persistence.core.errors import AuthorityRefusal
from tests.gateway import test_fork_subscriptions
from tests.gateway.test_fork_subscriptions import quota_snapshot
from tests.gateway.test_project_manager import project_gateway, rpc
from tests.gateway.test_shared_home import synthetic_owner
from tests.waiting import async_wait_until

fork_config = test_fork_subscriptions.fork_config
pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')

SONNET = 'claude-sonnet-5-6[1m]'
OPUS = 'claude-opus-5-6[1m]'
ROUTINE = 'Check whether the docs build passed and report its status.'
HARD = 'Design a new responsive UI for the settings screen.'


@pytest.mark.parametrize(('brief', 'tier'), [
    (ROUTINE, 'quick'),
    (HARD, 'design'),
    ('Fix the race condition during worker recovery.', 'hard'),
    ('Update the typo in `README.md`. No UI work.', 'quick'),
    ('Context for the team.\n\nGOAL: Check the deployment log for its final status.\n\nRULES\nRead only.', 'quick'),
    ('Goal: Check the current state of the service.\n\nThen add a new permission check to all write endpoints and update the database schema.', 'hard'),
    ('Verify the service status and update the database schema.', 'hard'),
    ('Goal: Check the service status.\n\n- Extend the work queue to consume events.', 'hard'),
    ('Goal: Check the build report.\n\nSteps:\n1. Run the lint check.\n2. Report the result.', 'quick'),
    ('In `numbers.py`, fix the off-by-one in the row count.', 'quick'),
    ('Add recovery at the worker boundary.\n\nNotes\n\nSteps\n\nTEST\nVerify the existing component still boots.', 'hard'),
    ('Do the thing.', 'hard'),
    pytest.param('x' * 12000, 'hard', id='oversized'),
])
def test_local_assessment(brief, tier):
    from agent import auto_route
    assert auto_route.assess_thread(brief)[0] == tier


@pytest.mark.asyncio
async def test_task_creation_pins_route_without_changing_personal_auto(tmp_path, monkeypatch, fork_config):
    async with project_gateway(tmp_path, monkeypatch) as gw:
        authority = gw.authority
        store = gw.store
        (store.scope.profile_dir / 'config.yaml').write_text(json.dumps(fork_config))
        models = {seat: [OPUS, SONNET] for seat in subscriptions.CLAUDE_SEATS}
        models[subscriptions.OPENAI_ROUTE] = [subscriptions.SOL]
        models[subscriptions.DEEPSEEK_ROUTE] = ['paid-fixture']
        monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *a, **k: SimpleNamespace(verified_models=models))
        bound = subscriptions.bindings(fork_config)
        quota = quota_snapshot(5, 20, weekly=(4, 8), max_used=8, max_weekly=88)
        for row in quota['accounts']:
            row['extra_usage_enabled'] = False
        monkeypatch.setattr(subscriptions, 'summary', lambda *a, **k: subscriptions.QuotaSummary(quota, bound))

        async def create(key, *, transport=None, **options):
            actor = replace(gw.owner, transport_id=transport) if transport else gw.owner
            with _profile_runtime_scope(store.scope.profile_dir, hydrate_secrets=False):
                ref = await project_board_sessions.create_task_chat(authority, actor, key, None, **options)
            frozen = json.loads(store.bindings.receipt(ref.session_id).policy['config_json'])['model']
            return ref.session_id, frozen['provider'], frozen['default']

        sid, provider, model = await create('routine', brief=ROUTINE)
        assert (provider, model) == ('claude-1', SONNET)
        audit = session_assist_db.try_get(store.scope.profile_dir, sid)
        assert (audit['provider'], audit['model'], audit['tier']) == (provider, model, 'quick')
        assert 'quota room' in session_assist.info_fields(authority, sid)['route_reason']
        assert (await create('design', transport='home-dispatch', brief=HARD))[1:] == ('claude-1', OPUS)
        assert (await create('no-brief', transport='project_manager'))[1:] == ('claude-1', OPUS)
        def projection_crash(*args):
            raise RuntimeError('projection interrupted after commit')

        with monkeypatch.context() as crash:
            crash.setattr(session_assist, 'record_thread_route', projection_crash)
            with pytest.raises(RuntimeError, match='projection interrupted'):
                await create('projection-crash', brief=ROUTINE)
        missed = local_session_id(authority.profile_id, gw.owner.subject, 'projection-crash')
        assert store.bindings.receipt(missed)
        retire_live_sessions(authority, [missed])  # cold restore from the durable receipt
        assert not session_assist_db.get(store.scope.profile_dir, missed)
        assert (await create('projection-crash', brief=ROUTINE))[0] == missed
        assert session_assist_db.get(store.scope.profile_dir, missed)['model'] == SONNET
        session_assist.mark_manual(authority, missed)
        assert (await create('projection-crash', brief=ROUTINE))[0] == missed
        assert session_assist_db.get(store.scope.profile_dir, missed)['auto_state'] == 'manual'
        manual, route, model_id = await create('explicit', brief=HARD, model=SONNET)
        assert (route, model_id) == ('claude-1', SONNET)
        audit = session_assist_db.try_get(store.scope.profile_dir, manual)
        assert (audit['auto_state'], audit['reason']) == ('manual', 'Manager picked the model')
        assert (await create('personal'))[1:] == ('claude-max', OPUS)
        with pytest.raises(AuthorityRefusal, match='model_resolution_failed'):
            await create('paid', brief=ROUTINE, model='paid-fixture')

        quota = quota_snapshot(5, 5, weekly=(100, None), max_used=100, max_weekly=5, openai=0)
        assert await create('routine', brief=ROUTINE) == (sid, provider, model)
        assert (await create('fallback', brief=ROUTINE))[1:] == (subscriptions.OPENAI_ROUTE, subscriptions.SOL)
        with pytest.raises(AuthorityRefusal, match='model_resolution_failed'):
            await create('cannot-substitute', brief=ROUTINE, model=SONNET)
        quota = quota_snapshot(5, 5, weekly=(100, None), max_used=100, max_weekly=5, openai=100)
        with pytest.raises(AuthorityRefusal, match='model_resolution_failed'):
            await create('all-spent', brief=ROUTINE)


@pytest.mark.asyncio
@pytest.mark.parametrize('cache_state', ['cold', 'reset', 'spent'])
async def test_creation_refreshes_quota_before_choosing_subscription(tmp_path, monkeypatch, fork_config, cache_state):
    from hermes_cli import models
    from hermes_constants import get_hermes_home

    seat = 'claude-1'
    now = subscriptions.time.time()
    monkeypatch.setattr(subscriptions, 'time', SimpleNamespace(time=lambda: now))
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *a, **k: SimpleNamespace(
        verified_models={seat: [SONNET], subscriptions.OPENAI_ROUTE: [subscriptions.SOL]},
    ))
    probes = []

    def snapshot(stamp, used, reset=None):
        rows = quota_snapshot(used, 100, weekly=(used, 100), max_used=100, max_weekly=100, openai=0)
        for row in rows['accounts']:
            row.update(observed_at=stamp, extra_usage_enabled=False)
            if row['id'] == seat and reset is not None:
                row['weekly']['resets_at'] = reset
        return rows

    async with project_gateway(tmp_path, monkeypatch) as gw:
        home = gw.store.scope.profile_dir
        (home / 'config.yaml').write_text(json.dumps(fork_config))
        with _profile_runtime_scope(home, hydrate_secrets=False):
            key = subscriptions._quota_cache_key(subscriptions.bindings(fork_config))
            if cache_state != 'cold':
                then = now - 10
                data = snapshot(then, 99, now - 1 if cache_state == 'reset' else None)
                models._store_cache_entry(key, {'at': then, 'quota': data})
                monkeypatch.setitem(subscriptions._CACHE, home, (subscriptions.bindings(fork_config), then, data))

            def collect(bound, stamp):
                probes.append(get_hermes_home())
                return snapshot(stamp, 10)

            monkeypatch.setattr(subscriptions, '_collect', collect)
            ref = await project_board_sessions.create_task_chat(gw.authority, gw.owner, 'create', None, brief=ROUTINE)
            audit = session_assist_db.try_get(home, ref.session_id)
            expected = ((subscriptions.OPENAI_ROUTE, subscriptions.SOL) if cache_state == 'spent' else (seat, SONNET))
            assert (audit['provider'], audit['model']) == expected
            await project_board_sessions.create_task_chat(gw.authority, gw.owner, 'create', None, brief=ROUTINE)
            assert probes == ([] if cache_state == 'spent' else [home])


@pytest.mark.asyncio
async def test_disabled_subscription_bindings_refuse_delegation_but_allow_personal(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as gw:
        (gw.store.scope.profile_dir / 'config.yaml').write_text(json.dumps({
            'model': {'provider': 'openai', 'default': 'paid-profile-model'},
            'fork_subscriptions': {'enabled': False},
        }))
        with _profile_runtime_scope(gw.store.scope.profile_dir, hydrate_secrets=False):
            with pytest.raises(AuthorityRefusal, match='model_resolution_failed'):
                await project_board_sessions.create_task_chat(gw.authority, gw.owner, 'agent', None, brief=ROUTINE)
            manual = await project_board_sessions.create_task_chat(gw.authority, gw.owner, 'person', None)
        receipt = gw.store.bindings.receipt(manual.session_id)
        assert json.loads(receipt.policy['config_json'])['model']['provider'] == 'openai'


def test_near_reset_does_not_choose_a_nearly_spent_login():
    week = subscriptions._window
    rows = [{**subscriptions._row('claude-1', 1000, week(20, 5000), week(10, 90000)), 'extra_usage_enabled': False},
            {**subscriptions._row('claude-2', 1000, week(30, 1100), week(92, 2000)), 'extra_usage_enabled': False}]
    models = {seat: SONNET for seat in ('claude-1', 'claude-2')}
    assert subscriptions.rank_thread_accounts({'accounts': rows}, models, now=1000) == 'claude-1'
    rows[1]['weekly'] = week(30, 2000)
    assert subscriptions.rank_thread_accounts({'accounts': rows}, models, now=1000) == 'claude-2'


@pytest.mark.parametrize(('raw', 'source', 'details', 'expected'), [
    (None, 'claude_code_get_usage', ('Extra usage: off (disabled)',), False),
    (None, 'claude_code_get_usage', ('Extra usage: 2 / 100',), True),
    (None, 'claude_code_get_usage', (), None),
    (None, 'other', ('Extra usage: off',), None),
    ({'extra_usage': {'is_enabled': True}}, 'claude_code_get_usage', ('Extra usage: off',), True),
])
def test_native_claude_usage_requires_confirmed_overage_off(monkeypatch, raw, source, details, expected):
    windows = [SimpleNamespace(label=label, used_percent=10, reset_at=None, scope='account')
               for label in ('Current session', 'Current week')]
    snapshot = SimpleNamespace(unavailable_reason=None, raw=raw, source=source, details=details, windows=windows)
    profile = SimpleNamespace(fetch_account_usage=lambda **_: snapshot)
    monkeypatch.setattr(subscriptions, '_claude_profile', lambda _: (profile, None, None))
    row = subscriptions._claude('claude-2', None, 1000)
    assert row['extra_usage_enabled'] is expected
    assert subscriptions._thread_claude_has_room(row) is (expected is False)


@pytest.mark.parametrize('alternate', ['eligible', 'nearly-spent', 'overage', 'stale', 'absent'])
@pytest.mark.parametrize('phase', ['turn', 'refusal'])
def test_delegated_seat_change_uses_verified_cached_quota(tmp_path, monkeypatch, fork_config, alternate, phase):
    from gateway import session_policy
    from hermes_cli import models

    monkeypatch.setattr(models, '_provider_models_cache_path', lambda: tmp_path / 'provider_models_cache.json')
    current, other = 'claude-1', 'claude-2'
    config = {**fork_config, 'model': {'provider': current}, THREAD_ROUTE: {'provider': current, 'model': SONNET}}
    used, extra = {'eligible': (10, False), 'nearly-spent': (96, False), 'overage': (10, True),
                   'stale': (10, False), 'absent': (10, False)}[alternate]
    now = subscriptions.time.time()
    rows = [subscriptions._row(current, now, subscriptions._window(99), subscriptions._window(99))]
    if alternate != 'absent':
        row = subscriptions._row(other, now if alternate != 'stale' else now - subscriptions.TTL - 1,
                                 subscriptions._window(used), subscriptions._window(used))
        rows.append({**row, 'extra_usage_enabled': extra})
    models._store_cache_entry(subscriptions._quota_cache_key(subscriptions.bindings(config)),
                              {'at': now, 'quota': {'accounts': rows}})
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *a, **k: SimpleNamespace(
        verified_models={current: [SONNET], other: [SONNET], subscriptions.OPENAI_ROUTE: [subscriptions.SOL]},
    ))
    monkeypatch.setattr(subscriptions, '_collect', lambda *a: pytest.fail('must not probe quota during a turn'))
    monkeypatch.setattr(seat_capability, 'seat_for', lambda *a: pytest.fail('must not use capability-only selector'))
    monkeypatch.setattr(subscriptions, 'pinned_runtime', lambda seat, *_: {
        'requested_provider': seat, 'api_key': 'synthetic-login-selector',
    })
    policy = SimpleNamespace(request_json='{}', config=lambda **_: config)
    monkeypatch.setattr(session_policy, 'active_policy', lambda: policy)
    monkeypatch.setattr(seat_capability, 'record_refusal', lambda *a: None)
    if phase == 'turn':
        if alternate == 'eligible':
            runtime, fallback = route_runtime(policy, config, SONNET, None)
            assert runtime['requested_provider'] == other
            assert fallback is None
        else:
            with pytest.raises(AuthorityRefusal, match='model_resolution_failed') as exc:
                route_runtime(policy, config, SONNET, None)
            assert 'Refresh subscription usage' in str(exc.value)
    else:
        agent = SimpleNamespace(requested_provider=current, model=SONNET, _swap_credential=lambda _: True)
        refusal = SimpleNamespace(reason=FailoverReason.model_entitlement)
        assert try_seat_failover(agent, refusal, SimpleNamespace()) is (alternate == 'eligible')
        assert agent.requested_provider == (other if alternate == 'eligible' else current)


def test_explicit_thread_login_never_switches(monkeypatch, fork_config):
    current, other = 'claude-1', 'claude-2'
    config = {**fork_config, 'model': {'provider': current}, THREAD_ROUTE: {
        'provider': current, 'model': SONNET, 'fixed_login': True,
    }}
    window, row = subscriptions._window, subscriptions._row
    monkeypatch.setattr(subscriptions, '_thread_quota', lambda _: {'accounts': [
        {**row(current, 10, window(96), window(10)), 'extra_usage_enabled': False},
        {**row(other, 10, window(10), window(10)), 'extra_usage_enabled': False},
    ]})
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *a, **k: SimpleNamespace(
        verified_models={current: [SONNET], other: [SONNET]},
    ))
    monkeypatch.setattr(subscriptions, 'pinned_runtime', lambda seat, *_: {'requested_provider': seat})
    policy = SimpleNamespace(request_json='{}')
    assert route_runtime(policy, config, SONNET, None, fallback=False)[0]['requested_provider'] == current
    with pytest.raises(AuthorityRefusal, match='model_resolution_failed'):
        route_runtime(policy, config, SONNET, None)


@pytest.mark.parametrize('entry', ['gateway', 'worker'])
@pytest.mark.parametrize('state', ['missing', 'expired', 'window-reset', 'reset-overage', 'paid-overage', 'unverified-model'])
def test_headless_turn_admission_refreshes_quota(tmp_path, monkeypatch, fork_config, entry, state):
    from gateway import session_policy
    from hermes_cli import models, runtime_provider
    from hermes_constants import get_hermes_home

    seat = 'claude-2'
    frozen = {**fork_config, 'model': {'provider': seat, 'default': SONNET},
              'fallback_providers': [{'provider': 'openai', 'model': 'paid-fixture'}],
              THREAD_ROUTE: {'provider': seat, 'model': SONNET}}
    policy = SimpleNamespace(request_json='{}', effective=lambda *_: (frozen, SONNET))
    bound = subscriptions.bindings(frozen)
    now = subscriptions.time.time()
    monkeypatch.setattr(subscriptions, 'time', SimpleNamespace(time=lambda: now))
    window = subscriptions._window(10)
    probes = []

    def quota(binding, now):
        assert binding == bound
        assert get_hermes_home() == tmp_path
        probes.append(now)
        return {'accounts': [{**subscriptions._row(seat, now, window, window),
                              'extra_usage_enabled': state in ('paid-overage', 'reset-overage')}]}

    def no_paid_fallback(*args, **kwargs):
        pytest.fail('delegated turn must not run the paid fallback')

    monkeypatch.setattr(session_policy, 'route_launch_key', lambda *_: None)
    monkeypatch.setattr(runtime_provider, 'resolve_runtime_with_fallback', no_paid_fallback)
    monkeypatch.setattr(subscriptions, '_collect', quota)
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *a, **k: SimpleNamespace(
        verified_models={seat: [OPUS if state == 'unverified-model' else SONNET]},
    ))
    monkeypatch.setattr(subscriptions, 'pinned_runtime', lambda route, *_: {
        'provider': subscriptions.DIRECTSDK, 'requested_provider': route, 'api_key': 'synthetic-selector',
        'base_url': 'http://127.0.0.1', 'api_mode': 'anthropic_messages',
    })

    def admit():
        if entry == 'worker':
            return worker_route(policy, {'api_key': None, 'fallback_model': frozen['fallback_providers']})
        return _resolve_policy_agent_runtime(SimpleNamespace(), policy, refresh_quota=True)[1]

    with _profile_runtime_scope(tmp_path, hydrate_secrets=False):
        if state == 'expired':
            then = now - subscriptions.TTL - 1
            models._store_cache_entry(subscriptions._quota_cache_key(bound), {'at': then, 'quota': {
                'accounts': [subscriptions._row(seat, then, window, window)],
            }})
        if state in ('window-reset', 'reset-overage'):
            then = now - 10
            data = {'accounts': [{**subscriptions._row(seat, then, subscriptions._window(10, now - 1), window),
                                  'extra_usage_enabled': False}]}
            models._store_cache_entry(subscriptions._quota_cache_key(bound), {'at': then, 'quota': data})
            monkeypatch.setitem(subscriptions._CACHE, tmp_path, (bound, then, data))
        if state in ('paid-overage', 'reset-overage', 'unverified-model'):
            with pytest.raises(subscriptions.ThreadSubscriptionUnavailable):
                admit()
        else:
            assert admit()['requested_provider'] == seat
            assert admit()['requested_provider'] == seat  # second turn, no new quota request
        assert len(probes) == (0 if state == 'unverified-model' else 1)


@pytest.mark.parametrize('first', ['create', 'turn'])
@pytest.mark.parametrize('result', ['stale', 'no-reading'])
def test_back_to_back_admissions_share_probe_cooldown(tmp_path, monkeypatch, fork_config, first, result):
    seat = 'claude-2'
    now = subscriptions.time.time()
    probes = []
    monkeypatch.setattr(subscriptions, 'time', SimpleNamespace(time=lambda: now))
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *a, **k: SimpleNamespace(
        verified_models={seat: [SONNET]},
    ))
    monkeypatch.setattr(subscriptions, 'pinned_runtime', lambda *a: pytest.fail('stale quota is ineligible'))

    def quota(bound, observed):
        probes.append(observed)
        window = subscriptions._window(10, observed - 1)
        return {'accounts': [] if result == 'no-reading' else [
            {**subscriptions._row(seat, observed, window, window), 'extra_usage_enabled': False},
        ]}

    def admit(entry):
        if entry == 'create':
            subscriptions.summary(fork_config, wait=True, thread_policy=True)
            with pytest.raises(AuthorityRefusal):
                subscriptions.thread_subscription(fork_config, claude_model=SONNET, openai_model=subscriptions.SOL)
        else:
            with pytest.raises(subscriptions.ThreadSubscriptionUnavailable):
                subscriptions.thread_runtime(seat, fork_config, SONNET, for_turn=True, refresh_quota=True)

    monkeypatch.setattr(subscriptions, '_collect', quota)
    with _profile_runtime_scope(tmp_path, hydrate_secrets=False):
        admit(first)
        # A managed worker has no in-process cache from the gateway.
        monkeypatch.setattr(subscriptions, '_CACHE', {})
        admit('turn' if first == 'create' else 'create')
        admit(first)
        assert len(probes) == 1
        now += 31
        admit(first)
        assert len(probes) == 2


@pytest.mark.asyncio
async def test_stalled_admission_quota_does_not_hold_the_gateway_loop(tmp_path, monkeypatch, fork_config):
    from gateway import session_policy
    from hermes_constants import get_hermes_home

    seat = 'claude-2'
    frozen = {**fork_config, 'model': {'provider': seat, 'default': SONNET},
              THREAD_ROUTE: {'provider': seat, 'model': SONNET}}
    policy = SimpleNamespace(request_json='{}', effective=lambda *_: (frozen, SONNET))
    started, release = Event(), Event()

    def quota(bound, now):
        assert get_hermes_home() == tmp_path
        started.set()
        if not release.wait(6):
            return {'accounts': []}
        window = subscriptions._window(10)
        return {'accounts': [{**subscriptions._row(seat, now, window, window),
                              'extra_usage_enabled': False}]}

    monkeypatch.setattr(session_policy, 'route_launch_key', lambda *_: None)
    monkeypatch.setattr(subscriptions, '_collect', quota)
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *a, **k: SimpleNamespace(
        verified_models={seat: [SONNET]},
    ))
    monkeypatch.setattr(subscriptions, 'pinned_runtime', lambda route, *_: {
        'provider': subscriptions.DIRECTSDK, 'requested_provider': route,
    })

    async with project_gateway(tmp_path, monkeypatch) as gw:
        with _profile_runtime_scope(tmp_path, hydrate_secrets=False):
            pending = asyncio.create_task(asyncio.to_thread(
                _resolve_policy_agent_runtime, gw.runner, policy, refresh_quota=True,
            ))
            try:
                await async_wait_until(started.is_set, timeout=3, what='quota probe to stall')
                # On-loop lookups (compression and context metadata) use the shared resolver too.
                with pytest.raises(subscriptions.ThreadSubscriptionUnavailable):
                    _resolve_policy_agent_runtime(gw.runner, policy, record_notice=False)
                result = await asyncio.wait_for(rpc(gw.viewer, 'projects.board.list', project_id=gw.pid), 3)
                assert result == {'cards': []}
                assert not pending.done()
            finally:
                release.set()
                model, runtime = await pending
            assert (model, runtime['requested_provider']) == (SONNET, seat)
