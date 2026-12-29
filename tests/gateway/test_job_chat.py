"""A job's own chat through canonical RPC, against an isolated profile store and a throwaway job."""
import asyncio
from dataclasses import replace
import json
from types import SimpleNamespace

import pytest

from gateway import session_job_chat as chat
from gateway.session_home_threads import prepare_home_history
from gateway.session_authority import SessionAuthority
from gateway.session_policy import policy_for_source
from gateway.session_results import execution_result
from persistence.core.errors import AuthorityRefusal
from session_rules.turns import HOME_HISTORY_DIGEST
from tests.fixtures.storage_read import conversation
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import synthetic_owner
from tests.waiting import async_wait_until
from tools.registry import registry
from tools.schemas import get_tool_definitions

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


@pytest.fixture
def owned(monkeypatch):
    monkeypatch.setattr(chat, 'host_owner_subject', lambda: 'test-owner')


def make_job(home, **fields):
    from hermes_cli.web_server_cron import _cron_store_scope
    with _cron_store_scope(home) as jobs:
        return jobs.create_job(prompt='Collect the sample headlines. ' * 20, schedule='every 2h',
                               name='Throwaway digest', **fields)['id']


def in_store(home, name, *args, **kwargs):
    from hermes_cli.web_server_cron import _cron_store_scope
    with _cron_store_scope(home) as jobs:
        return getattr(jobs, name)(*args, **kwargs)


async def resolve(env, job):
    return await rpc(env.viewer, 'routines.chat.resolve', id=job)


@pytest.mark.asyncio
async def test_each_job_keeps_one_unlisted_chat(tmp_path, monkeypatch, owned):
    async with project_gateway(tmp_path, monkeypatch) as env:
        job, other = make_job(tmp_path), make_job(tmp_path)
        first, again = await asyncio.gather(resolve(env, job), resolve(env, job))
        sid = first['session_id']
        assert again['session_id'] == sid and first['created'] != again['created']
        assert (await resolve(env, other))['session_id'] != sid
        assert env.store.sessions.get(sid).title.startswith('Job: Throwaway digest')
        seed_messages(env.store, sid, {'role': 'user', 'content': 'Why did it fail?'},
                      {'role': 'assistant', 'content': 'The feed was down.'})
        for params in ({}, {'include_hidden': True}, {'scope': 'stored', 'picker': True, 'chats_only': True},
                       {'scope': 'stored', 'query': 'Why did it'}):
            rows = (await rpc(env.viewer, 'session.list', **params))['sessions']
            assert sid not in {row.get('session_id') or row.get('id') for row in rows}, params
        assert sid not in {row['id'] for row in (await rpc(env.viewer, 'session.active_list'))['sessions']}
        with pytest.raises(AuthorityRefusal, match='not_found'):
            await chat.resolve(env.authority, env.owner, 'no-such-job')
        with pytest.raises(AuthorityRefusal, match='permission_denied'):
            await chat.resolve(env.authority, replace(env.owner, subject='another-person'), job)
        # A chat retention removed does not strand the job.
        env.store.state_meta.set(chat._KEY + job, 'local-gone')
        assert (await resolve(env, job))['created'] is True


@pytest.mark.asyncio
async def test_the_note_is_sent_once_per_context_and_carries_no_job_content(tmp_path, monkeypatch, owned):
    async with project_gateway(tmp_path, monkeypatch) as env:
        job = make_job(tmp_path)
        sid = (await resolve(env, job))['session_id']
        monkeypatch.setattr(registry, 'get_entry', lambda name: object())  # as inside the turn's tool scope

        def turn(text):
            note = chat.guidance(env.authority, sid)
            seed_messages(env.store, sid, {'role': 'user', 'content': text, 'api_content': f'{text}\n\n{note}'},
                          {'role': 'assistant', 'content': 'Noted.'})
            return note

        first = turn('What does this do?')
        assert job in first and 'Throwaway digest' in first
        assert 'sample headlines' not in first and len(first) < 1200
        assert turn('And now?') == '' and turn('Still?') == ''
        env.store.messages.compact(sid, [])
        assert turn('Back again.') == first
        in_store(tmp_path, 'remove_job', job)
        assert 'no longer exists' in turn('Hello?')
        assert chat.guidance(env.authority, 'an-ordinary-chat') == ''


async def reset(env, sid):
    env.viewer.actor = replace(env.viewer.actor, capabilities=env.viewer.actor.capabilities | {'session:control'})
    before = await rpc(env.viewer, 'session.resume', session_id=sid)
    done = await rpc(env.viewer, 'session.mutate', session_id=sid, operation='reset', payload={}, request_id='new',
                     expected_revision=before['revision'], expected_generation=before['execution_generation'])
    return done['target_session_id']


@pytest.mark.asyncio
async def test_new_starts_the_same_jobs_chat_over(tmp_path, monkeypatch, owned):
    from gateway import one_off_archive
    from gateway.session_active_chats import eligible
    async with project_gateway(tmp_path, monkeypatch) as env:
        job = make_job(tmp_path)
        sid = (await resolve(env, job))['session_id']
        note = chat.guidance(env.authority, sid)
        seed_messages(env.store, sid, {'role': 'user', 'content': 'Hi', 'api_content': f'Hi\n\n{note}'},
                      {'role': 'assistant', 'content': 'Hello.'})
        assert chat.guidance(env.authority, sid) == ''
        fresh = await reset(env, sid)
        assert fresh != sid and (await resolve(env, job))['session_id'] == sid
        assert chat.guidance(env.authority, sid) == note  # the new context has not been told yet
        # The new transcript is still this job's chat, not one of the person's own.
        seed_messages(env.store, fresh, {'role': 'user', 'content': 'Again'}, {'role': 'assistant', 'content': 'Yes.'})
        assert chat.job_of(env.store, fresh) == job and not eligible(env.store, fresh)
        chats, _ = one_off_archive._due(env.authority, 1e12)
        assert fresh not in {row['id'] for row in chats}
        rows = (await rpc(env.viewer, 'session.list', scope='stored', include_hidden=True))['sessions']
        assert not {sid, fresh} & {row.get('session_id') or row.get('id') for row in rows}


@pytest.mark.asyncio
async def test_new_gives_a_project_manager_its_full_guidance_again(tmp_path, monkeypatch, owned):
    from gateway import session_project_manager_tools as tools
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = (await rpc(env.viewer, 'projects.manager.resolve', project_id=env.pid))['session_id']
        monkeypatch.setattr(tools, 'turn_tools', lambda agent: {'project_thread'})  # as inside the manager's tool turn
        full = tools.guidance(env.authority, sid)
        seed_messages(env.store, sid, {'role': 'user', 'content': 'Hi', 'api_content': f'Hi\n\n{full}'},
                      {'role': 'assistant', 'content': 'Hello.'})
        assert tools._GUIDANCE not in tools.guidance(env.authority, sid)
        await reset(env, sid)
        assert tools._GUIDANCE in tools.guidance(env.authority, sid)


@pytest.mark.asyncio
async def test_a_turn_reads_its_own_job_on_demand(tmp_path, monkeypatch, owned):
    async with project_gateway(tmp_path, monkeypatch) as env:
        job = make_job(tmp_path)
        sid = (await resolve(env, job))['session_id']
        in_store(tmp_path, 'save_job_output', job, 'begin ' + 'x' * 20000 + ' end')

        def failed_run():
            from cron import executions
            from hermes_cli.web_server_cron import _cron_store_scope
            with _cron_store_scope(tmp_path):
                run = executions.create_execution(job, source='builtin')
                executions.finish_execution(run['id'], success=False, error='Feed timed out')
        failed_run()

        def call(event, **args):
            ctx = SimpleNamespace(session_id=sid, enabled_toolsets=[], disabled_toolsets=[])
            owner = (env.authority, sid, env.authority.executing[sid])
            with chat.tool_scope(ctx, owner, policy_for_source(env.runner, event.source)):
                names = {item['function']['name'] for item in get_tool_definitions(
                    enabled_toolsets=ctx.enabled_toolsets, disabled_toolsets=[], quiet_mode=True,
                    skip_tool_search_assembly=True)}
                assert 'this_job' in names
                result = json.loads(registry.dispatch('this_job', args, session_id=sid))
            assert registry.get_entry('this_job') is None and ctx.enabled_toolsets == []
            return result

        seen = {}

        async def model(event):
            seen['setup'] = await asyncio.to_thread(call, event, action='setup')
            seen['runs'] = await asyncio.to_thread(call, event, action='runs')
            seen['output'] = await asyncio.to_thread(call, event, action='output', file=seen['runs']['output_files'][0])
            seen['outside'] = await asyncio.to_thread(call, event, action='output', file='../jobs.json')
            execution_result.get()['result'] = {'final_response': 'Read.', 'failed': False}
            return 'Read.'

        env.runner._handle_message = model
        await rpc(env.viewer, 'session.resume', session_id=sid, include_inventory=False)
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='why', text='Why did it fail?')
        await async_wait_until(lambda: 'outside' in seen, what='the turn read its job')
        assert seen['setup']['job_id'] == job and seen['setup']['deliver']
        assert seen['setup']['prompt'].count('sample headlines') == 20
        run, = seen['runs']['runs']
        assert run['status'] == 'failed' and 'Feed timed out' in run['error']
        text = seen['output']['text']
        assert text.startswith('begin') and text.endswith('end') and len(text) < 8200
        assert 'error' in seen['outside']


@pytest.mark.asyncio
async def test_only_a_cold_chat_rolls_over(tmp_path, monkeypatch, owned):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = (await resolve(env, make_job(tmp_path)))['session_id']
        seed_messages(env.store, sid, *[row for i in range(200) for row in (
            {'role': 'user', 'content': f'Question {i}. ' + 'detail ' * 60},
            {'role': 'assistant', 'content': f'Answer {i}. ' + 'detail ' * 60})])
        entry = SimpleNamespace(session_id=sid, session_key=env.authority.sessions[sid].route)
        history = conversation(env.store, sid)
        busy = {'sessions': {'home_thread_idle_seconds': 0, 'home_thread_daily_hour': -1,
                             'coordinator_history_tokens': 4000}}
        assert await prepare_home_history(env.runner, entry, history, busy) == history
        monkeypatch.setattr('gateway.session_home_threads._idle_gap_elapsed', lambda *args: True)
        cold = {'sessions': {**busy['sessions'], 'home_thread_idle_seconds': 60}}
        rolled = await prepare_home_history(env.runner, entry, history, cold)
        assert [row['display_kind'] for row in rolled] == [HOME_HISTORY_DIGEST]
