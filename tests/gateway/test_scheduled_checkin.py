"""A scheduled run the main agent or a manager created can follow up for it, through a real cron admission."""
import asyncio
from contextlib import asynccontextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading
import time
from types import SimpleNamespace

import pytest

from cron import executions, jobs, scheduler, scheduler_prompt
from gateway import agent_outbox as outbox, asks, session_agent_message as messages, session_cron
from gateway.session_contract import SessionRef
from gateway.session_coordinator_tools import REPORT_ACTIONS, REPORT_TOOLSET
from tests.gateway.test_agent_message import admissions, agent_thread, finish, message, use_owner
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway, resolve
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.waiting import async_wait_until
from tools.registry import registry

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


@asynccontextmanager
async def checkins(tmp_path, monkeypatch):
    """The project gateway with a main agent, a manager and one thread; ``fire`` runs a schedule's turn."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        use_owner(env, monkeypatch)
        monkeypatch.setattr('gateway.run._load_gateway_config', lambda *_: {'model': {}, 'platform_toolsets': {'cli': []}})
        env.main = (await _resume(env.viewer))['session_id']
        env.boss = (await resolve(env))['session_id']
        env.thread, env.name = agent_thread(env, 'voice')
        env.heard = []

        async def model(event):
            env.heard.append((event.source.chat_id, event.text))
            return finish()
        env.runner._handle_message = model

        def schedule(creator, **more):
            return jobs.create_job(prompt='Check on them.', schedule='every 1h', deliver='local', name='Morning check', model='test/model',
                                   creator_session_id=creator, **more)

        async def fire(job, act):
            """Run *job* once; *act* gets the frozen job and a caller for the run's agent tool.
            Without *act* the real scheduler runs a real agent."""
            done = []

            def run_job(frozen, **kwargs):
                sid = receipt['session_id']
                call = lambda **args: json.loads(registry.dispatch('desktop_project', args, session_id=sid, task_id=sid))
                done.append(act(SimpleNamespace(job=frozen, call=call, sid=sid)))
                return True, 'document', 'answer', None

            if act:
                monkeypatch.setattr(scheduler, 'run_job', run_job)
            fired = executions.create_execution(job['id'], source='test')['id']
            receipt = await session_cron.operation(
                env.authority, 'submit', {'job_id': job['id'], 'request_id': fired, 'extra_prompt': None})
            env.authority._schedule(SessionRef(env.authority.profile_id, receipt['session_id']))
            await async_wait_until(lambda: not env.store.admissions.list(session_id=receipt['session_id']), what='the run')
            if not act:
                return receipt['session_id']
            assert done, 'the run did not reach its model'
            return done[0]

        env.fire, env.new_schedule = fire, schedule
        with jobs.use_cron_store(tmp_path / 'cron'):
            yield env


@pytest.mark.asyncio
@pytest.mark.parametrize('who', ['main', 'boss'])
async def test_a_check_in_messages_as_its_agent_and_the_answer_reaches_that_agents_chat(tmp_path, monkeypatch, who):
    async with checkins(tmp_path, monkeypatch) as env:
        creator = getattr(env, who)
        to = env.boss if who == 'main' else env.thread

        def act(run):
            assert run.job['_agent_toolset'] == REPORT_TOOLSET and 'escalate' in run.job['_agent_note']
            return run.call(action='message', name=to, text='What is your new time?')

        sent = await env.fire(env.new_schedule(creator), act)
        assert sent['success'], sent
        await async_wait_until(lambda: any(sid == to for sid, _ in env.heard), what='the check-in')
        stored = admissions(env, to)[0].payload
        assert stored['agent_message_v1']['session_id'] == creator
        assert 'Scheduled check-in "Morning check"' in stored['text']
        assert 'scheduled run "Morning check"' in stored['cli_turn_v1']['api_text']

        async def model(event):
            env.heard.append((event.source.chat_id, event.text))
            if event.source.chat_id == to:
                env.answer = await message(to, stored['agent_message_v1']['agent_name'], 'By 15:00.')
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=to, input_id='go', text='Answer it')
        await async_wait_until(lambda: any(sid == creator and 'By 15:00.' in text for sid, text in env.heard), what='the answer')


@pytest.mark.asyncio
async def test_a_check_in_can_escalate_and_settle_and_does_not_clear_an_open_ask(tmp_path, monkeypatch):
    async with checkins(tmp_path, monkeypatch) as env:
        first, second = (asks.create(env.store, session_id=sid, seq=1, project_id=env.pid, kind='question',
                                     text=text, why='His call.', level='main')
                         for sid, text in ((env.thread, 'Ship it?'), (agent_thread(env, 'screen')[0], 'Which name?')))

        def act(run):
            told = run.call(action='message', name=env.thread, text='How is it going?')
            still = {ask['id'] for ask in asks.listed(env.store)}
            return told, still, run.call(action='escalate', ask=first['id'], text='Ship build 41?'), run.call(
                action='settle', ask=second['id'], text='The name is in the notes.')

        told, still, up, settled = await env.fire(env.new_schedule(env.main), act)
        assert told['success'] and still == {first['id'], second['id']}, 'a routine check-in is not the answer'
        assert up['with'] == 'the user' and settled['success'], (up, settled)
        left, = asks.listed(env.store)
        assert (left['id'], left['level'], left['message']) == (first['id'], 'person', 'Ship build 41?')


@pytest.mark.asyncio
async def test_a_check_in_never_replaces_the_question_its_chat_has_open(tmp_path, monkeypatch):
    async with checkins(tmp_path, monkeypatch) as env:
        ask = {'action': 'ask', 'text': 'Ship build 41?', 'why': 'His call.'}
        first = await env.fire(env.new_schedule(env.main), lambda run: run.call(**ask))
        assert first['success'] and first['with'] == 'the user', first
        other, same = await env.fire(env.new_schedule(env.main), lambda run: [
            run.call(**{**ask, 'text': 'Should build 41 go out?'}), run.call(**ask)])
        assert not other['success'] and first['ask'] in other['error'] and 'Ship build 41?' in other['error'], other
        assert same['ask'] == first['ask']
        left, = asks.listed(env.store)
        assert (left['id'], left['level'], left['session_id']) == (first['ask'], 'person', env.main)


@pytest.mark.asyncio
async def test_a_check_in_cannot_start_work_and_other_schedules_get_no_agent_tool(tmp_path, monkeypatch):
    async with checkins(tmp_path, monkeypatch) as env:
        refused = await env.fire(env.new_schedule(env.main), lambda run: [
            run.call(action=action, name='New', number=12)
            for action in ('create', 'switch', 'configure', 'link_pr', 'complete', 'merge', '')])
        assert all(not item['success'] and 'own message' in item['error'] for item in refused), refused
        for creator, more in ((env.thread, {}), (None, {}), ('gone', {}), (env.main, {'enabled_toolsets': []})):
            job = env.new_schedule(creator)
            # A stored job cannot give itself the tool either.
            jobs.update_job(job['id'], {**more, '_agent_toolset': REPORT_TOOLSET, '_agent_note': 'You may.'})

            def act(run):
                with pytest.raises(ValueError, match='Only a running project thread'):
                    messages.send(env.authority, run.sid, env.thread, 'Hello')
                return run.job
            if more:
                act = lambda run: run.job
            frozen = await env.fire(job, act)
            assert '_agent_toolset' not in frozen and '_agent_note' not in frozen, creator
        assert admissions(env, env.thread) == []


@pytest.mark.asyncio
async def test_held_check_ins_stay_apart_from_the_agents_own_words_and_go_out_under_the_limit(tmp_path, monkeypatch):
    async with checkins(tmp_path, monkeypatch) as env:
        job = env.new_schedule(env.main)
        sent = await env.fire(job, lambda run: [
            run.call(action='message', name=env.thread, text=f'Check {number}') for number in range(4)])
        assert [item['status'] == 'held' for item in sent] == [False, False, True, True], sent
        assert 'limit' in sent[2]['note']

        async def model(event):
            env.heard.append((event.source.chat_id, event.text))
            if event.source.chat_id == env.main and 'Tell it' in event.text:
                env.own = await message(env.main, env.thread, 'My own words', kind='result')
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=env.main, input_id='go', text='Tell it')
        await async_wait_until(lambda: any('My own words' in text for _, text in env.heard), what='the main agent\'s words')
        assert env.own['status'] != 'held' and len(outbox.entries(env.store)) == 2
        assert not any('Check 2' in text for sid, text in env.heard if sid == env.thread)

        await messages.flush(env.authority, now=time.time() + 3700)  # due by its clock, still over the limit
        assert len(outbox.entries(env.store)) == 2
        saved = json.loads(env.store.state_meta.get(outbox.SENT_KEY))
        aged = json.dumps({who: [at - 3700 for at in times] for who, times in saved.items()})
        assert env.store.state_meta.replace(outbox.SENT_KEY, env.store.state_meta.get(outbox.SENT_KEY), aged)
        await messages.flush(env.authority, now=time.time() + 7400)
        await async_wait_until(lambda: any('Check 2' in text and 'Check 3' in text for _, text in env.heard), what='both, as one')
        assert outbox.entries(env.store) == []
        assert sum(map(len, json.loads(env.store.state_meta.get(outbox.SENT_KEY)).values())) == 3


@pytest.mark.asyncio
async def test_the_scheduled_limits_are_stored(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        now = 1_000_000.0
        assert [outbox.reserve_scheduled(env.store, 'a', now) for _ in range(3)] == [0, 0, 3600]
        assert [outbox.reserve_scheduled(env.store, who, now) for who in ('b', 'b', 'c', 'c')] == [0] * 4
        assert outbox.reserve_scheduled(env.store, 'd', now + 60) == 3540, 'six an hour in all'
        # Everything counted lives in state.db, so a restart changes nothing.
        assert len(json.loads(env.store.state_meta.get(outbox.SENT_KEY))['a']) == 2
        for hour in range(1, 6):
            assert [outbox.reserve_scheduled(env.store, 'a', now + hour * 3601) for _ in range(2)] == [0, 0]
        assert outbox.reserve_scheduled(env.store, 'a', now + 6 * 3601) == pytest.approx(86400 - 6 * 3601), 'twelve a day'


def test_the_run_gets_the_tool_and_is_told_so(monkeypatch):
    job = {'id': 'j', 'prompt': 'Check.', 'enabled_toolsets': ['file']}
    marked = {**job, '_agent_toolset': REPORT_TOOLSET, '_agent_note': '[desktop_project works here.]\n\n'}
    made = []
    for item in (job, marked):
        scheduler._construct_cron_agent(lambda **kwargs: made.append(kwargs), item, {}, scheduler._CronAgentSetup(),
                                        workdir=None, session_id='s', session_db=None)
    assert REPORT_TOOLSET not in made[0]['enabled_toolsets'] and REPORT_TOOLSET in made[1]['enabled_toolsets']
    assert 'desktop_project' not in scheduler_prompt._build_job_prompt(job)
    assert 'desktop_project works here' in scheduler_prompt._build_job_prompt(marked)
    assert set(REPORT_ACTIONS) == {'agents', 'message', 'ask', 'escalate', 'settle', 'read', 'stopped', 'release'}


class _Model(BaseHTTPRequestHandler):
    """Escalates the ask on its first call, then ends."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.server.requests.append(body)
        used = any(item.get('role') == 'tool' for item in body.get('messages', []))
        message = {'role': 'assistant', 'content': 'Asked him.' if used else None}
        if not used:
            message['tool_calls'] = [{'id': 'up', 'index': 0, 'type': 'function', 'function': {
                'name': 'desktop_project', 'arguments': json.dumps(self.server.call)}}]
        frame = {'id': 'reply', 'model': 'test-model', 'usage': {'prompt_tokens': 1, 'completion_tokens': 1, 'total_tokens': 2},
                 'choices': [{'index': 0, 'finish_reason': 'stop' if used else 'tool_calls',
                              'delta' if body.get('stream') else 'message': message}]}
        payload = json.dumps(frame).encode()
        if body.get('stream'):
            payload = b'data: ' + payload + b'\n\ndata: [DONE]\n\n'
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream' if body.get('stream') else 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


@pytest.mark.asyncio
async def test_a_real_scheduled_agent_escalates_to_the_person(tmp_path, monkeypatch):
    """The real scheduler and agent: the model is offered the tool, calls it, and the ask becomes his question."""
    server = ThreadingHTTPServer(('127.0.0.1', 0), _Model)
    server.requests = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f'http://127.0.0.1:{server.server_port}/v1'
    try:
        async with checkins(tmp_path, monkeypatch) as env:
            (tmp_path / 'config.yaml').write_text(json.dumps({
                'model': {'provider': 'custom', 'default': 'test-model', 'base_url': url, 'api_key': 'loopback-only'},
                'auxiliary': {'title_generation': {'enabled': False}}}))
            ask = asks.create(env.store, session_id=env.thread, seq=1, project_id=env.pid, kind='question',
                              text='Ship it?', why='His call.', level='main')
            server.call = {'action': 'escalate', 'ask': ask['id'], 'text': 'Ship build 41?'}
            await env.fire(env.new_schedule(env.main, enabled_toolsets=['file']), None)
            first, *_, last = [request for request in server.requests if 'tools' in request]
            assert 'desktop_project' in json.dumps(first['tools']), 'the model is offered it'
            assert 'desktop_project works here' in json.dumps(first['messages'])
            assert json.loads(last['messages'][-1]['content']) == {'success': True, 'ask': ask['id'], 'with': 'the user'}
            left, = asks.listed(env.store)
            assert (left['level'], left['message']) == ('person', 'Ship build 41?')
    finally:
        server.shutdown()
        server.server_close()
