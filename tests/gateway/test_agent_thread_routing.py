"""Delegated thread routing at the canonical session creation boundary."""
from dataclasses import replace
import json
from types import SimpleNamespace

import pytest

from gateway import project_board_sessions, session_assist
from gateway.run import _profile_runtime_scope
from hermes_cli import fork_subscriptions as subscriptions, session_assist_db
from persistence.core.errors import AuthorityRefusal
from tests.gateway import test_fork_subscriptions
from tests.gateway.test_fork_subscriptions import quota_snapshot
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import synthetic_owner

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
    ('In `numbers.py`, fix the off-by-one in the row count.', 'quick'),
    ('Add recovery at the worker boundary.\n\nNotes\n\nSteps\n\nTEST\nVerify the existing component still boots.', 'hard'),
    ('Do the thing.', 'hard'),
    ('x' * 12000, 'hard'),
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


def test_near_reset_does_not_choose_a_nearly_spent_login():
    week = lambda used, reset: subscriptions._window(used, reset)
    rows = [subscriptions._row('claude-1', 1000, week(20, 5000), week(10, 90000)),
            subscriptions._row('claude-2', 1000, week(30, 1100), week(92, 2000))]
    models = {seat: SONNET for seat in ('claude-1', 'claude-2')}
    assert subscriptions.rank_thread_accounts({'accounts': rows}, models, now=1000) == 'claude-1'
    rows[1]['weekly'] = week(30, 2000)
    assert subscriptions.rank_thread_accounts({'accounts': rows}, models, now=1000) == 'claude-2'
