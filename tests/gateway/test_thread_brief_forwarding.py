"""The brief a coordinator writes reaches the model choice of the thread it starts."""
import asyncio
import json

import pytest

from gateway import session_home_dispatch as home
from hermes_cli import session_assist_db
from tests.gateway.test_agent_thread_routing import HARD, OPUS, ROUTINE, SONNET
from tests.gateway.test_home_dispatch import _tool, rpc
from tests.gateway.test_project_board_status import finish
from tests.gateway.test_project_manager import project_gateway, resolve, tool_call
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.gateway.thread_routing_fixtures import seed_thread_subscription
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


@pytest.mark.asyncio
@pytest.mark.parametrize('coordinator', ['manager', 'home'])
async def test_a_coordinators_brief_picks_the_model_of_its_new_thread(tmp_path, monkeypatch, coordinator):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(home, 'host_owner_subject', lambda: env.owner.subject)
        monkeypatch.setattr(home, '_start_supervisor', lambda authority: None)
        parent = (await (resolve(env) if coordinator == 'manager' else _resume(env.viewer)))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=parent, include_inventory=False)
        seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        monkeypatch.setattr(type(env.authority), '_schedule', env.schedule)
        launches = {}
        cases = [
            ('Routine', ROUTINE, {}, (SONNET, 'quick', 'Inferred:')),
            ('Design', HARD, {}, (OPUS, 'design', 'Inferred:')),
            ('Declared routine', 'Add a supplied link to the release notes.',
             {'routing_class': 'routine'}, (SONNET, 'quick', 'Declared routine')),
            ('Declared hard', ROUTINE + ' Report the outcome.',
             {'routing_class': 'hard'}, (OPUS, 'hard', 'Declared hard')),
            ('Declared design', 'Create a new settings layout.',
             {'routing_class': 'design'}, (OPUS, 'design', 'Declared design')),
        ]
        if coordinator == 'manager':
            cases.append(('Explicit model', 'Refresh the release note link.',
                          {'routing_class': 'routine', 'model': OPUS}, (OPUS, None, 'Manager picked')))

        async def model(event):
            if event.source.chat_id == parent:
                for title, brief, routing, _ in cases:
                    args = {'title': title, 'brief': brief, **routing}
                    launches[title] = await (
                        asyncio.to_thread(tool_call, env, event, 'project_thread', args) if coordinator == 'manager'
                        else asyncio.to_thread(_tool, env.authority, env.runner, event, args))
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=parent, input_id='go', text='Start both')
        await async_wait_until(lambda: len(launches) == len(cases) and not any(
            env.store.admissions.list(session_id=sid) for sid in (parent, *(one.get('session_id', parent) for one in launches.values()))),
            what='every turn')

        for title, _, _, (model_id, tier, reason) in cases:
            assert 'session_id' in launches[title], launches
            sid = launches[title]['session_id']
            pinned = json.loads(env.store.bindings.receipt(sid).policy['config_json'])['model']['default']
            recorded = session_assist_db.get(env.store.scope.profile_dir, sid)
            assert (pinned, recorded['tier']) == (model_id, tier)
            assert recorded['reason'].startswith(reason)
