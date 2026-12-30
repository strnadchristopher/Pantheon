"""An approval nobody answers: its viewers are told, every Needs You list says so, and the work can go on."""
import asyncio

import pytest

from approval import context as approval_context, gate
from gateway import session_waiting as waiting
from hermes_cli import projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway.test_home_attention import _approval, _card, _chat, _clarify, _owner, _row
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import _resume, synthetic_owner

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def _write(env, sid, generation, path, monkeypatch, seconds):
    """The real protected-file gate, published the way a turn publishes it."""
    from tools.file_tools_write_guards import _check_protected_instruction_write
    route = 'route-' + sid
    monkeypatch.setattr(approval_context, '_get_approval_timeout', lambda: seconds)
    token = approval_context.set_current_session_key(route)
    gate.register_gateway_notify(route, lambda data: env.authority.register_approval(
        sid, generation, route, data, timeout_s=seconds))
    try:
        return _check_protected_instruction_write([str(path)])
    finally:
        gate.unregister_gateway_notify(route)
        approval_context.reset_current_session_key(token)


def _running(env, monkeypatch, sid, generation):
    env.authority.executing[sid] = generation
    monkeypatch.setattr(env.authority, 'with_running_generation', lambda _sid, _gen, action: action())


def _events(env, sid, monkeypatch):
    seen, stream = [], env.authority.sessions[sid].event_stream
    publish = stream.publish

    def record(session_id, payload, **kwargs):
        seen.append((kwargs.get('event_type'), dict(payload)))
        return publish(session_id, payload, **kwargs)

    monkeypatch.setattr(stream, 'publish', record)
    return seen


@pytest.mark.asyncio
async def test_a_missed_approval_is_told_kept_and_asked_again(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        await _resume(env.viewer)
        sid, target = _chat(env, 'writes-rules', project_id=env.pid), tmp_path / 'AGENTS.md'
        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            _card(db, env, env.pid, 'rules', 'needs_you', session=sid, detail='Can I write it?')
        _running(env, monkeypatch, sid, 4)
        events = _events(env, sid, monkeypatch)

        blocked = await asyncio.to_thread(_write, env, sid, 4, target, monkeypatch, 0)
        assert 'timed out' in blocked and not target.exists(), 'silence is never consent'
        kind, asked = events[0]
        assert kind == 'approval.request' and asked['targets'] == [str(target)] and asked['choices'] == ['once', 'deny']
        assert asked['why'] == 'Protected agent-instruction file' and asked['timeout_s'] == 0
        assert events[1] == ('approval.settled', {'prompt_id': asked['prompt_id'], 'execution_generation': 4,
                                                  'outcome': 'timeout'})

        env.authority.executing.pop(sid)
        group, row = _row(await rpc(env.viewer, 'home.attention'), sid)
        assert group == 'needs_you' and row['waiting_on'] == 'approval_timeout'
        assert row['line'] == 'Write to AGENTS.md' and row['ask']['prompt_id'] == asked['prompt_id']
        assert row['ask']['kind'] == 'answer', 'an older client still opens the chat'
        overview = await rpc(env.viewer, 'home.overview')
        assert overview['projects'][0]['needs'][0]['waiting_on'] == 'approval_timeout'

        env.authority.__dict__.pop('_missed_approvals')  # a restart
        params = dict(session_id=sid, prompt_id=asked['prompt_id'])
        assert await rpc(env.viewer, 'approval.missed', **{**params, 'prompt_id': 'other'}, action='dismiss') == {
            'status': 'already_handled'}
        sent = []

        async def submit(actor, request, **_kwargs):
            sent.append(request)

        monkeypatch.setattr(env.authority, 'submit', submit)
        assert await rpc(env.viewer, 'approval.missed', **params, action='ask_again') == {'status': 'asked'}
        assert str(target) in sent[0].payload['text'] and sent[0].ref.session_id == sid
        assert await rpc(env.viewer, 'approval.missed', **params, action='ask_again') == {'status': 'already_handled'}
        assert len(sent) == 1 and waiting.missed(env.authority, sid) is None


@pytest.mark.asyncio
async def test_asking_again_replaces_the_missed_one_and_an_answer_says_how_it_ended(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = _chat(env, 'asks-twice')
        _running(env, monkeypatch, sid, 2)
        target = tmp_path / 'AGENTS.md'
        await asyncio.to_thread(_write, env, sid, 2, target, monkeypatch, 0)
        assert waiting.waiting_on(env.authority, sid) == 'approval_timeout'

        events = _events(env, sid, monkeypatch)
        write = asyncio.create_task(asyncio.to_thread(_write, env, sid, 2, target, monkeypatch, 30))
        for _ in range(500):
            if events and waiting.missed(env.authority, sid) is None:
                break
            await asyncio.sleep(0.01)
        assert waiting.waiting_on(env.authority, sid) == 'approval'
        controls = env.authority.sessions[sid].controls
        prompt, = controls.snapshot(sid, 2)
        assert 0 < prompt['remaining_s'] <= prompt['timeout_s'] == 30
        assert controls.respond(sid, 2, prompt['prompt_id'], {'choice': 'once'})['status'] == 'resolved'
        assert await write is None
        assert [payload.get('outcome') for kind, payload in events if kind == 'approval.settled'] == ['approved']
        assert waiting.missed(env.authority, sid) is None


@pytest.mark.asyncio
async def test_a_timeout_a_poll_pruned_first_is_still_told(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = _chat(env, 'pruned')
        _running(env, monkeypatch, sid, 2)
        entry = _approval(env, sid, 2, 'route-p', 'appr-p')
        controls = env.authority.sessions[sid].controls
        prompt = dict(controls.pending['appr-p'][1])
        events = _events(env, sid, monkeypatch)
        gate._gateway_queues.pop('route-p')
        assert controls.snapshot(sid, 2) == () and entry is not None
        waiting.timed_out(env.authority, sid, prompt)
        assert [payload.get('outcome') for _, payload in events] == [None, 'timeout']
        assert waiting.missed(env.authority, sid)['prompt_id'] == 'appr-p'


@pytest.mark.asyncio
async def test_each_kind_of_wait_reads_as_itself(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        await _resume(env.viewer)
        approval, question, idle = _chat(env, 'approval'), _chat(env, 'question'), _chat(env, 'idle')
        env.authority.executing.update({approval: 2, question: 3})
        _approval(env, approval, 2, 'route-k', 'appr-k')
        _clarify(env, question, 3, 'q-k', ['A', 'B'])
        feed = await rpc(env.viewer, 'home.attention')
        assert _row(feed, approval)[1]['waiting_on'] == 'approval'
        assert _row(feed, question)[1]['waiting_on'] == 'clarify'
        assert waiting.waiting_on(env.authority, idle) is None
        listed = {row['id']: row.get('waiting_on')
                  for row in (await rpc(env.viewer, 'session.active_list'))['sessions']}
        assert listed.get(approval) == 'approval' and listed.get(question) == 'clarify' and not listed.get(idle)
        gate._gateway_queues.pop('route-k', None)
