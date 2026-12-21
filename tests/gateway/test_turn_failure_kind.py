"""G4: every failed turn says why, in one sentence and one stable kind, and offers the logins that could take it."""
import time
from types import SimpleNamespace

import pytest

from agent.error_surface import build_error_surface_from_exception, build_error_surface_from_result
from agent.turn_failure_kind import KINDS, describe, kind_of, sentence_for
from gateway import session_subscriptions
from gateway.session_local import create_local_session
from gateway.session_settlement_recovery import completion_payload
from tests.fixtures.storage_read import transcript_rows
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import synthetic_owner


ROW = {'admission_id': 'a1', 'request_id': 'r1'}


@pytest.mark.parametrize('result, kind', [
    ({'failed': True, 'failure_reason': 'billing', 'error': '402'}, 'subscription_exhausted'),
    ({'failed': True, 'failure_reason': 'model_entitlement', 'error': 'Usage credits are required'},
     'subscription_exhausted'),
    ({'failed': True, 'failure_reason': 'auth_permanent', 'error': '401'}, 'auth_expired'),
    ({'failed': True, 'failure_reason': 'rate_limit', 'error': '429'}, 'rate_limited'),
    ({'failed': True, 'failure_reason': 'timeout', 'error': 'read timeout'}, 'network'),
    ({'failed': True, 'error': 'peer closed connection without sending complete message body'}, 'network'),
    ({'failed': True, 'failure_reason': 'model_not_found', 'error': '404'}, 'model_unavailable'),
    ({'failed': True, 'failure_reason': 'overloaded', 'error': '529'}, 'model_unavailable'),
    ({'failed': True, 'failure_reason': 'interpreter_shutdown', 'error': 'bye'}, 'gateway_restarting'),
    ({'failed': True, 'failure_reason': 'loop_error', 'error': 'KeyError'}, 'internal'),
])
def test_every_classified_failure_has_a_stable_kind_and_one_sentence(result, kind):
    surface = build_error_surface_from_result(result, provider='claude-max', model='claude-opus-5-5')
    assert surface['kind'] == kind and kind in KINDS
    sentence = surface['sentence']
    assert sentence and '\n' not in sentence and '/' not in sentence and sentence.endswith('.')


def test_a_held_cold_send_names_its_size_as_people_say_it():
    for tokens, size in ((412_300, '412k'), (1_240_000, '1.2M'), (2_000_000, '2M')):
        sentence = sentence_for('compaction_held', {'tokens': tokens})
        assert f'(about {size} tokens)' in sentence and 'compacting' in sentence and 'shrinking' not in sentence


def test_an_exception_surface_is_described_too():
    surface = build_error_surface_from_exception(RuntimeError('boom'))
    assert surface['kind'] == 'internal' and surface['sentence']


def test_a_spent_subscription_names_the_login_and_when_it_comes_back():
    resets = time.time() + 3600
    sentence = sentence_for('subscription_exhausted', {'provider': 'claude-max', 'resets_at': resets})
    assert sentence.startswith('Claude Max has used up its limit until ') and 'another subscription' in sentence
    assert kind_of({'layer': 'billing', 'code': 'usage_window'}) == 'subscription_exhausted'


def test_a_failed_turn_with_no_classified_reason_is_no_longer_bare():
    """Before G4 a failed result carrying neither ``failure_reason`` nor ``error`` (a worker that died, an
    exception the loop never caught) published ``status: error`` with no surface: the phone said "turn failed"."""
    complete = completion_payload(ROW, {'outcome': 'failed'}, None, {'result': {}})
    assert complete['status'] == 'error'
    assert complete['error_surface']['kind'] == 'internal'
    assert complete['error_surface']['sentence'].endswith('Try again.')
    complete = completion_payload(ROW, {'outcome': 'failed'}, None, None)
    assert complete['error_surface']['kind'] == 'internal'


def test_a_completed_turn_carries_no_surface():
    complete = completion_payload(ROW, {'outcome': 'completed'}, 'done', {'result': {'final_response': 'done'}})
    assert 'error_surface' not in complete


def test_alternatives_leave_out_the_spent_login_and_rank_by_headroom(monkeypatch):
    accounts = [
        {'id': 'claude-max', 'label': 'Claude Max', 'five_hour': {'status': 'known', 'remaining_pct': 0},
         'weekly': {'status': 'known', 'remaining_pct': 40}},
        {'id': 'claude-1', 'label': 'Claude 1', 'five_hour': {'status': 'known', 'remaining_pct': 30},
         'weekly': {'status': 'known', 'remaining_pct': 80}},
        {'id': 'claude-2', 'label': 'Claude 2', 'five_hour': {'status': 'known', 'remaining_pct': 90},
         'weekly': {'status': 'known', 'remaining_pct': 70}},
        {'id': 'openai', 'label': 'OpenAI', 'five_hour': {'status': 'unknown'}, 'weekly': {'status': 'unknown'}},
    ]
    subs = session_subscriptions.subscriptions
    monkeypatch.setattr(subs, 'bindings', lambda config: SimpleNamespace(enabled=True))
    monkeypatch.setattr(subs, 'summary', lambda config, **kw: {'accounts': accounts})
    models = {'claude-max': ['claude-opus-5-5'], 'claude-1': ['claude-opus-5-5'], 'claude-2': ['claude-sonnet-5-5'],
              'fork-openai': ['gpt-6.2-sol']}
    monkeypatch.setattr(subs, '_cached_catalog', lambda bound, **kw: SimpleNamespace(verified_models=models))
    found = session_subscriptions.usable_routes({}, exclude={'claude-1'})
    assert [(item['route'], item['model']) for item in found] == [('claude-2', 'claude-sonnet-5-5'),
                                                                  ('fork-openai', 'gpt-6.2-sol')]
    assert found[0]['label'] == 'Claude 2' and found[0]['remaining_pct'] == 70
    surface = describe({'layer': 'billing', 'code': 'usage_window', 'retryable': True, 'provider': 'claude-max'})
    monkeypatch.setattr(session_subscriptions, 'usable_routes', lambda config, exclude=(), model=None: ['x'] if exclude else [])
    monkeypatch.setattr('hermes_cli.config.load_config', dict)
    authority = SimpleNamespace(profile_id='/tmp/profile-that-does-not-matter')
    assert session_subscriptions.failure_alternatives(authority, surface) == ['x']
    assert session_subscriptions.failure_alternatives(authority, describe({'layer': 'gateway', 'code': 'x',
                                                                           'retryable': True})) == []


@pytest.mark.asyncio
@pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')
async def test_retry_with_rewinds_the_failed_prompt_and_sends_it_again_once(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture',
                                                                 request_id='spent')).session_id
        seed_messages(env.store, sid, {'role': 'user', 'content': 'Summarise the build log'})
        await rpc(env.viewer, 'session.resume', session_id=sid)
        switched = []

        async def mutate(ref, params):
            if params['operation'] == 'model':
                switched.append(params['payload'])
                return {'ok': True}
            return await type(env.viewer).mutate(env.viewer, ref, params)
        monkeypatch.setattr(env.viewer, 'mutate', mutate)
        first = await rpc(env.viewer, 'prompt.retry_with', session_id=sid, route='claude-2',
                          model='claude-sonnet-5-5', request_id='retry-1')
        assert switched == [{'provider': 'claude-2', 'model': 'claude-sonnet-5-5'}]
        assert first['route'] == 'claude-2' and first['admission_id']
        users = [row for row in transcript_rows(env.store, sid) if row['role'] == 'user']
        assert len(users) <= 1  # the failed prompt was taken back out; the resend writes it once
        again = await rpc(env.viewer, 'prompt.retry_with', session_id=sid, route='claude-2',
                          model='claude-sonnet-5-5', request_id='retry-1')
        assert again['replayed'] and again['admission_id'] == first['admission_id'] and len(switched) == 1
        admitted = [row for row in env.store.admissions.list(session_id=sid) if row.request_id == 'retry-1']
        assert len(admitted) == 1 and admitted[0].payload.get('text') == 'Summarise the build log'


@pytest.mark.asyncio
@pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')
async def test_retry_that_cannot_be_admitted_keeps_the_failed_prompt(tmp_path, monkeypatch):
    from persistence.core.errors import AuthorityRefusal

    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture',
                                                                 request_id='keep-failed')).session_id
        seed_messages(env.store, sid, {'role': 'user', 'content': 'Keep this failed prompt'})
        await rpc(env.viewer, 'session.resume', session_id=sid)

        async def mutate(ref, params):
            if params['operation'] == 'model':
                return {'ok': True}
            return await type(env.viewer).mutate(env.viewer, ref, params)

        async def refuse(*args, **kwargs):
            raise AuthorityRefusal('queue_full')

        monkeypatch.setattr(env.viewer, 'mutate', mutate)
        monkeypatch.setattr(env.authority, 'submit', refuse)
        result = await env.viewer.dispatch({
            'jsonrpc': '2.0', 'id': 1, 'method': 'prompt.retry_with',
            'params': {'session_id': sid, 'route': 'claude-backup', 'model': 'fixture', 'request_id': 'retry'},
        })
        assert result['error']['data']['reason'] == 'queue_full'
        assert [row['content'] for row in transcript_rows(env.store, sid) if row['role'] == 'user'] == [
            'Keep this failed prompt'
        ]


@pytest.mark.asyncio
@pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')
async def test_retry_cannot_rewind_a_prompt_another_client_just_sent(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture',
                                                                 request_id='stale-turn')).session_id
        seed_messages(env.store, sid, {'role': 'user', 'content': 'The failed prompt'})
        await rpc(env.viewer, 'session.resume', session_id=sid)

        async def mutate(ref, params):
            if params['operation'] == 'model':
                seed_messages(env.store, sid, {'role': 'user', 'content': 'A newer prompt from the phone'})
                return {'ok': True}
            return await type(env.viewer).mutate(env.viewer, ref, params)

        monkeypatch.setattr(env.viewer, 'mutate', mutate)
        result = await env.viewer.dispatch({
            'jsonrpc': '2.0', 'id': 1, 'method': 'prompt.retry_with',
            'params': {'session_id': sid, 'route': 'claude-backup', 'model': 'fixture', 'request_id': 'retry'},
        })
        assert result['error']['data']['reason'] == 'stale_generation'
        assert [row['content'] for row in transcript_rows(env.store, sid) if row['role'] == 'user'] == [
            'The failed prompt', 'A newer prompt from the phone'
        ]
