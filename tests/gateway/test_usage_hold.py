"""A chat stopped by a spent subscription is held until someone chooses or the usage comes back.

Real admission, drain, settlement and RPC entry points against an isolated home. The provider's limit
stop, the usage readings, the model switch, compaction and the clock are simulated.
"""
import asyncio
import json
import time
from contextlib import asynccontextmanager
from types import SimpleNamespace

import pytest
import uvicorn
from starlette.applications import Starlette
from starlette.routing import WebSocketRoute
from websockets.asyncio.client import connect

from gateway import session_ingress, session_mutations, usage_hold
from gateway.session_authority import SessionAuthority, initialize_session_authority
from gateway.session_contract import SessionRef
from gateway.session_controls import AuthorityConnection
from gateway.session_local import create_local_session
from gateway.usage_hold import state
from hermes_cli import fork_subscriptions, seat_capability
from persistence.conversation.messages import NewMessage
from persistence.core.errors import AuthorityRefusal
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import synthetic_owner
from tests.waiting import async_wait_until
from tui_gateway.ws import handle_ws

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')

OPUS = 'claude-opus-5-6'
TRANSPORT = 'claude-subscription-directsdk-experimental'
ASK = 'Finish the sample report'


def _window(remaining):
    if remaining is None:
        return {'status': 'unknown', 'remaining_pct': None, 'resets_at': None}
    return {'status': 'known', 'remaining_pct': remaining, 'resets_at': None}


class Usage:
    """The cached usage summary and verified catalog."""

    def __init__(self):
        self.remaining = {'claude-max': None, 'claude-1': 71, 'claude-2': 0, fork_subscriptions.CODEX: None}
        self.observed_at = time.time() - 60
        self.openai = ['gpt-6.2-sol', 'gpt-6.3-astra']

    def summary(self, config, **_):
        rows = [{'id': key, 'label': fork_subscriptions.LABELS[key], 'observed_at': self.observed_at,
                 'five_hour': _window(value), 'weekly': _window(value)} for key, value in self.remaining.items()]
        return fork_subscriptions.QuotaSummary({'enabled': True, 'accounts': rows},
                                               fork_subscriptions.bindings(config))

    def catalog(self, bound, **_):
        models = {**{seat: [OPUS] for seat in fork_subscriptions.CLAUDE_SEATS}, 'fork-openai': self.openai}
        return SimpleNamespace(models=models, verified_models=models)


def _config(home):
    seats = {seat: {'directory': str(home / seat), 'identity_sha256': f'sample-{seat}'}
             for seat in fork_subscriptions.CLAUDE_SEATS}
    return {'fork_subscriptions': {'enabled': True, 'accounts': {**seats, fork_subscriptions.CODEX: {
        'identity_sha256': 'sample-openai'}}}}


def _stop(**over):
    return {'layer': 'provider', 'code': 'rate_limit', 'retryable': True, 'provider': TRANSPORT, 'model': OPUS,
            'resets_at': time.time() + 3600, 'message': 'limit reached', **over}


@asynccontextmanager
async def gateway(tmp_path, monkeypatch, *, real_mutations=False):
    usage, turns, mutations = Usage(), [], []
    monkeypatch.setattr(fork_subscriptions, 'summary', usage.summary)
    monkeypatch.setattr(fork_subscriptions, '_cached_catalog', usage.catalog)
    monkeypatch.setattr(seat_capability, 'refusals', lambda *a, **k: {})
    # No seat has real credentials; the model commit only needs the transport it would use.
    monkeypatch.setattr(fork_subscriptions, 'pinned_runtime',
                        lambda provider, config, model=None: {'api_mode': 'chat_completions', 'provider': provider,
                                                              'base_url': '', 'api_key': 'sample'})
    (tmp_path / 'config.yaml').write_text(json.dumps(_config(tmp_path)), encoding='utf-8')
    env = SimpleNamespace(usage=usage, turns=turns, ran={}, mutations=mutations, surface=_stop(), fail=1,
                          compaction={'summary': {'aborted': False}}, gate=None, offset=0.0)
    monkeypatch.setattr(state, '_now', lambda: time.time() + env.offset)

    async def execute(authority, ref, row):
        turns.append(row)
        env.ran.setdefault(ref.session_id, []).append(row['payload']['text'])
        authority.persistence.messages.append(ref.session_id, NewMessage(role='user', content=row['payload']['text']))
        failed = env.fail > 0
        env.fail -= 1
        result = ({'final_response': '', 'failed': True, 'completed': False, 'error': 'limit reached',
                   'error_surface': env.surface, 'messages': []} if failed
                  else {'final_response': 'done', 'messages': []})
        authority.pending_results[row['admission_id']] = {'result': result, 'usage': {}}
        return result['final_response']

    async def mutate(authority, actor, ref, params, **_):
        mutations.append((params['operation'], params['payload'], ref.session_id))
        if params['operation'] == 'compress':
            if env.gate is not None:
                await env.gate.wait()
            if isinstance(env.compaction, Exception):
                raise env.compaction
            return env.compaction
        return {'session_id': ref.session_id}

    monkeypatch.setattr(session_ingress, 'execute_admission', execute)
    if not real_mutations:
        monkeypatch.setattr(session_mutations, '_mutate_session', mutate)
    async with project_gateway(tmp_path, monkeypatch) as made:
        monkeypatch.setattr(SessionAuthority, '_schedule', made.schedule)
        env.__dict__.update(runner=made.runner, authority=made.authority, owner=made.owner, store=made.store,
                            viewer=made.viewer, frames=made.frames)
        _stop_watch(env.authority)
        try:
            yield env
        finally:
            _stop_watch(env.authority)
            tasks = [t for t in getattr(env.authority, 'usage_holds', SimpleNamespace(tasks={})).tasks.values()]
            tasks += [live.task for live in env.authority.sessions.values() if live.task]
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)


def _stop_watch(authority):
    holds = getattr(authority, 'usage_holds', None)
    if holds is not None and holds.watch is not None:
        holds.watch.cancel()
        holds.loop = None


def _client(env, frames):
    viewer = AuthorityConnection(env.authority, SimpleNamespace(write=lambda f: frames.append(f) or True), {
        'provider': 'local', 'user_id': env.owner.subject, 'profile_id': env.authority.profile_id,
        'instance_id': env.authority.instance_id, 'capabilities': env.owner.capabilities, 'native_bootstrap': True})
    return viewer


def _holds_seen(frames):
    return [f['params']['payload']['hold'] for f in frames
            if f.get('params', {}).get('type') == 'usage_hold.changed']


def _completions(frames):
    return [f['params']['payload'] for f in frames if f.get('params', {}).get('type') == 'message.complete']


def chat(env, name='held', seat='claude-1', **extra):
    return create_local_session(env.authority, env.owner, dict(
        source='gui', provider=seat, model=OPUS, request_id=name, **extra)).session_id


async def settle(env, sid):
    for _ in range(20):
        live = env.authority.sessions.get(sid)
        holds = env.authority.usage_holds
        tasks = [t for t in (holds.tasks.get(sid), live and live.task) if t and not t.done()]
        if not tasks:
            return
        await asyncio.wait(tasks, timeout=10)


async def say(env, sid, text=ASK, request_id='ask', viewer=None):
    result = await rpc(viewer or env.viewer, 'prompt.submit', session_id=sid, text=text,
                       submission_id=request_id)
    await settle(env, sid)
    return result


async def stopped(env, name='held', **extra):
    """A chat whose first turn ran out of usage, with one attached client."""
    sid = chat(env, name, **extra)
    await rpc(env.viewer, 'session.resume', session_id=sid)
    await say(env, sid)
    return sid, (await rpc(env.viewer, 'usage_hold.get', session_id=sid))['hold']


async def choose(env, hold, option, request_id='tap-1', viewer=None, expected='offered'):
    result = await rpc(viewer or env.viewer, 'usage_hold.choose', session_id=hold['session_id'],
                       hold_id=hold['hold_id'], option_id=option, expected_state=expected, request_id=request_id)
    await settle(env, hold['session_id'])
    return result


def continuations(env, sid):
    return [r for r in env.store.admissions.list(session_id=sid, pending_only=False)
            if r.request_id.startswith(usage_hold.REQUEST_PREFIX)]


@pytest.mark.asyncio
async def test_a_spent_subscription_offers_the_other_ones(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        other = []
        sid = chat(env)
        for viewer in (env.viewer, _client(env, other)):
            await rpc(viewer, 'session.resume', session_id=sid)
        await say(env, sid)
        hold = _holds_seen(env.frames)[-1]
        assert hold == _holds_seen(other)[-1]
        assert hold['state'] == 'offered' and hold['reason'] == 'usage_limit' and hold['revision'] == 1
        # The transport is not the seat: the chat's pinned seat ran out.
        assert hold['exhausted'] == {'route': 'claude-1', 'label': 'Claude 1', 'model': OPUS,
                                     'model_label': 'Opus 5.6'}
        assert hold['sentence'] == 'Claude 1 ran out of usage.'
        # Claude 2 is spent and Claude 1 is the spent seat; unknown usage is null.
        assert [(o['id'], o.get('model_label'), o.get('remaining_pct')) for o in hold['options']] == [
            ('switch:claude-max', 'Opus 5.6', None), ('switch:fork-openai', '6.3 Astra', None), ('wait', None, None)]
        assert hold['options'][-1]['resets_at'] == hold['resets_at'] == env.surface['resets_at']
        completion = _completions(env.frames)[-1]
        assert completion['error_surface']['usage_hold_id'] == hold['hold_id']
        assert 'claude-1' not in {a['route'] for a in completion['error_surface']['alternatives']}
        types = [f['params']['type'] for f in env.frames if f.get('method') == 'event']
        assert types.index('message.complete') < types.index('usage_hold.changed')
        assert len(env.turns) == 1


@pytest.mark.asyncio
async def test_without_the_preferred_model_openai_offers_what_it_has(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        env.usage.openai = ['gpt-6.2-sol']
        _sid, hold = await stopped(env)
        openai = next(o for o in hold['options'] if o.get('route') == 'fork-openai')
        assert (openai['model'], openai['model_label']) == ('gpt-6.2-sol', '6.2 Sol')


@pytest.mark.asyncio
async def test_one_choice_clears_every_client_and_continues_once_ahead_of_queued_input(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        other = []
        sid, hold = await stopped(env)
        second = _client(env, other)
        resumed = await rpc(second, 'session.resume', session_id=sid)
        assert resumed['usage_hold'] == hold  # a client that joins late
        # A machine's input queued on a held chat waits.
        env.authority.persistence.admissions.admit(
            epoch=env.authority.epoch, principal_id=env.owner.subject, session_id=sid, request_id='queued',
            payload={'text': 'queued follow-up'}, gate=None)
        env.authority._schedule(SessionRef(env.authority.profile_id, sid))
        await settle(env, sid)
        assert len(env.turns) == 1

        env.gate = asyncio.Event()
        first = await rpc(env.viewer, 'usage_hold.choose', session_id=sid, hold_id=hold['hold_id'],
                          option_id='switch:claude-max', expected_state='offered', request_id='tap-1')
        assert first['outcome'] == 'accepted' and first['hold']['state'] == 'switching'
        await async_wait_until(lambda: any(m[0] == 'compress' for m in env.mutations), what='compaction')
        await async_wait_until(lambda: _holds_seen(other)[-1]['phase'] == 'compacting', what='progress on the other client')
        assert _holds_seen(other)[-1]['options'] == []
        late = await choose_raw(env, hold, 'switch:fork-openai', 'tap-2', second)
        assert late['outcome'] == 'already_chosen' and late['hold']['selection']['route'] == 'claude-max'
        again = await choose_raw(env, hold, 'switch:claude-max', 'tap-1', env.viewer)
        assert again['outcome'] == 'accepted'
        env.gate.set()
        await settle(env, sid)

        cleared = _holds_seen(other)[-1]
        assert cleared['state'] == 'resolved' and cleared['resolution']['outcome'] == 'continued'
        assert cleared['resolution']['resolved_by'] == 'choice' and cleared['resolution']['route'] == 'claude-max'
        revisions = [h['revision'] for h in _holds_seen(other)]
        assert revisions == sorted(set(revisions))
        assert [m[0] for m in env.mutations] == ['model', 'compress']
        assert env.mutations[0][1] == {'provider': 'claude-max', 'model': OPUS}
        assert len(continuations(env, sid)) == 1
        texts = [t['payload']['text'] for t in env.turns]
        assert texts[0] == ASK and texts[1].endswith(ASK) and texts[1].startswith('[System note')
        assert texts[2] == 'queued follow-up' and len(texts) == 3
        assert env.turns[1]['payload']['display_v1'] == {'kind': 'hidden'}
        done = await choose_raw(env, hold, 'wait', 'tap-3', second)
        assert done['outcome'] == 'already_resolved'


async def choose_raw(env, hold, option, request_id, viewer, expected='offered'):
    return await rpc(viewer, 'usage_hold.choose', session_id=hold['session_id'], hold_id=hold['hold_id'],
                     option_id=option, expected_state=expected, request_id=request_id)


@asynccontextmanager
async def served(env):
    """The authority behind the production WebSocket handler, on a loopback port."""
    identity = {'provider': 'local', 'user_id': env.owner.subject, 'profile_id': env.authority.profile_id,
                'instance_id': env.authority.instance_id, 'capabilities': env.owner.capabilities,
                'native_bootstrap': True}

    async def endpoint(ws):
        await handle_ws(ws, auth_identity=identity)

    app = Starlette(routes=[WebSocketRoute('/api/ws', endpoint)])
    app.state.session_authority = env.authority
    server = uvicorn.Server(uvicorn.Config(app, host='127.0.0.1', port=0, log_level='warning', lifespan='off'))
    task = asyncio.create_task(server.serve())
    await async_wait_until(lambda: server.started, what='the loopback server')
    try:
        yield f"ws://127.0.0.1:{server.servers[0].sockets[0].getsockname()[1]}/api/ws"
    finally:
        server.should_exit = True
        await task


class SocketClient:
    def __init__(self, ws):
        self.ws, self.frames, self.next_id = ws, [], 0
        self.reader = asyncio.create_task(self._read())

    async def _read(self):
        async for frame in self.ws:
            self.frames.append(json.loads(frame))

    async def call(self, method, **params):
        self.next_id += 1
        sent = self.next_id
        await self.ws.send(json.dumps({'jsonrpc': '2.0', 'id': sent, 'method': method, 'params': params}))
        reply = await async_wait_until(lambda: next((f for f in self.frames if f.get('id') == sent), None), what=method)
        assert 'result' in reply, reply
        return reply['result']


@pytest.mark.asyncio
async def test_over_real_sockets_one_client_chooses_and_the_other_clears(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env, served(env) as url, connect(url) as a, connect(url) as b:
        desktop, phone = SocketClient(a), SocketClient(b)
        sid = chat(env)
        for client in (desktop, phone):
            await client.call('session.resume', session_id=sid)
            ready = next(f for f in client.frames if f.get('params', {}).get('type') == 'gateway.ready')
            assert 'usage_hold' in ready['params']['payload']['features']
        await desktop.call('prompt.submit', session_id=sid, text=ASK, submission_id='ask')
        for client in (desktop, phone):
            await async_wait_until(lambda c=client: _holds_seen(c.frames), what='the hold on both clients')
        hold = _holds_seen(phone.frames)[-1]
        assert hold == _holds_seen(desktop.frames)[-1] and hold['state'] == 'offered'

        tap = dict(session_id=sid, hold_id=hold['hold_id'], expected_state='offered')
        assert (await phone.call('usage_hold.choose', option_id='switch:claude-max', request_id='phone',
                                 **tap))['outcome'] == 'accepted'
        for client in (desktop, phone):
            await async_wait_until(lambda c=client: _holds_seen(c.frames)[-1]['state'] == 'resolved',
                                   what='the card clearing on both clients')
        late = await desktop.call('usage_hold.choose', option_id='switch:fork-openai', request_id='desktop', **tap)
        assert late['outcome'] == 'already_resolved' and late['hold']['resolution']['route'] == 'claude-max'
        await settle(env, sid)
        assert [m[0] for m in env.mutations] == ['model', 'compress']
        assert len(continuations(env, sid)) == 1 and len(env.turns) == 2


@pytest.mark.asyncio
async def test_two_clients_choosing_at_once_get_one_switch(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        second = _client(env, [])
        await rpc(second, 'session.resume', session_id=sid)
        results = await asyncio.gather(
            choose_raw(env, hold, 'switch:claude-max', 'a', env.viewer),
            choose_raw(env, hold, 'switch:fork-openai', 'b', second))
        await settle(env, sid)
        assert sorted(r['outcome'] for r in results) == ['accepted', 'already_chosen']
        assert [m[0] for m in env.mutations] == ['model', 'compress'] and len(continuations(env, sid)) == 1


@pytest.mark.asyncio
async def test_wait_keeps_the_chat_and_a_stale_offered_tap_loses(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        refused = await choose(env, hold, 'switch:claude-2', 'nope')
        assert refused['outcome'] == 'option_unavailable'
        waited = await choose(env, hold, 'wait')
        assert waited['outcome'] == 'accepted' and waited['hold']['state'] == 'waiting'
        assert [o['kind'] for o in waited['hold']['options']] == ['switch', 'switch']
        stale = await choose(env, hold, 'switch:claude-max', 'old-screen')
        assert stale['outcome'] == 'already_chosen' and stale['hold']['state'] == 'waiting'
        switched = await choose(env, hold, 'switch:claude-max', 'from-waiting', expected='waiting')
        assert switched['outcome'] == 'accepted' and len(continuations(env, sid)) == 1
        missing = await env.viewer.dispatch({'id': 9, 'method': 'usage_hold.choose', 'params': {
            'session_id': sid, 'hold_id': 'uh_missing', 'option_id': 'wait', 'expected_state': 'offered',
            'request_id': 'x'}})
        assert missing['error']['data']['reason'] == 'not_found'


@pytest.mark.asyncio
@pytest.mark.parametrize('clients', [0, 2])
async def test_the_reset_continues_the_chat_once(tmp_path, monkeypatch, clients):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, _ = await stopped(env)
        frames = [[] for _ in range(clients)]
        await env.viewer.close()
        for seen in frames:
            await rpc(_client(env, seen), 'session.resume', session_id=sid)
        holds = env.authority.usage_holds
        await usage_hold.tick(holds)
        await settle(env, sid)
        assert holds.latest(sid)['state'] == 'offered' and not continuations(env, sid)
        env.offset = 3601
        await asyncio.gather(usage_hold.tick(holds), usage_hold.tick(holds))
        await settle(env, sid)
        await usage_hold.tick(holds)
        await settle(env, sid)
        ended = holds.latest(sid)
        assert ended['state'] == 'resolved' and ended['resolution']['resolved_by'] == 'reset'
        assert ended['resolution']['route'] == 'claude-1' and not env.mutations
        assert len(continuations(env, sid)) == 1 and len(env.turns) == 2
        for seen in frames:
            assert _holds_seen(seen)[-1]['resolution']['outcome'] == 'continued'


@pytest.mark.asyncio
async def test_a_tap_racing_the_reset_continues_once(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        env.offset = 3601
        holds = env.authority.usage_holds
        tapped, _ = await asyncio.gather(choose_raw(env, hold, 'switch:claude-max', 'tap', env.viewer),
                                         usage_hold.tick(holds))
        await settle(env, sid)
        assert tapped['outcome'] in {'accepted', 'already_chosen', 'already_resolved'}
        assert len(continuations(env, sid)) == 1


@pytest.mark.asyncio
async def test_the_watcher_fires_on_its_own(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        env.surface = _stop(resets_at=time.time() + 1.5)
        sid, _ = await stopped(env)
        usage_hold.watch(env.authority)
        await async_wait_until(lambda: len(env.turns) == 2, what='the reset')
        assert len(continuations(env, sid)) == 1


@pytest.mark.asyncio
async def test_unknown_reset_waits_for_a_newer_reading_and_does_not_loop(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        env.surface, env.fail = _stop(code='usage_window', resets_at=None), 2
        sid, hold = await stopped(env)
        assert hold['resets_at'] is None and hold['options'][-1]['resets_at'] is None
        holds = env.authority.usage_holds
        env.usage.remaining['claude-1'] = 40  # observed before the stop: says nothing
        await usage_hold.tick(holds)
        assert holds.latest(sid)['state'] == 'offered'
        env.usage.observed_at = time.time() + 1
        await usage_hold.tick(holds)
        await settle(env, sid)
        again = holds.latest(sid)  # the continuation ran into the model's limit again
        assert again['state'] == 'offered' and again['hold_id'] != hold['hold_id']
        assert again['revision'] > hold['revision'] and len(env.turns) == 2
        env.usage.observed_at = time.time() + 2
        await usage_hold.tick(holds)
        await settle(env, sid)
        assert holds.latest(sid)['state'] == 'offered' and len(env.turns) == 2  # backed off
        env.offset = 16 * 60
        await usage_hold.tick(holds)
        await settle(env, sid)
        assert len(env.turns) == 3


@pytest.mark.asyncio
async def test_the_revision_moves_only_on_a_real_change(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        holds = env.authority.usage_holds
        await usage_hold.tick(holds)
        assert holds.latest(sid)['revision'] == hold['revision']
        env.usage.remaining['claude-max'] = 12
        await usage_hold.tick(holds)
        fresh = holds.latest(sid)
        assert fresh['revision'] == hold['revision'] + 1 and fresh['options'][0]['remaining_pct'] == 12.0


@pytest.mark.asyncio
@pytest.mark.parametrize('surface', [
    _stop(resets_at=None), _stop(code='overloaded'), _stop(code='auth'), _stop(code='model_entitlement'),
    _stop(code='network', resets_at=None)],
    ids=['short-429', 'overload', 'auth', 'model-entitlement', 'network'])
async def test_other_failures_open_no_hold(tmp_path, monkeypatch, surface):
    async with gateway(tmp_path, monkeypatch) as env:
        env.surface = surface
        _sid, hold = await stopped(env)
        assert hold is None and not _holds_seen(env.frames)
        assert 'usage_hold_id' not in _completions(env.frames)[-1]['error_surface']


@pytest.mark.asyncio
@pytest.mark.parametrize('marker', [{'unattended': True}, {'finite': True}])
async def test_unattended_and_cron_turns_open_no_hold(tmp_path, monkeypatch, marker):
    async with gateway(tmp_path, monkeypatch) as env:
        sid = chat(env)
        env.authority.persistence.admissions.admit(
            epoch=env.authority.epoch, principal_id=env.owner.subject, session_id=sid, request_id='job',
            payload={'text': ASK, **marker}, gate=None)
        env.authority._schedule(SessionRef(env.authority.profile_id, sid))
        await asyncio.sleep(0)
        await async_wait_until(lambda: env.turns and not env.authority.executing, what='the turn')
        assert env.authority.usage_holds.latest(sid) is None


@pytest.mark.asyncio
async def test_a_new_message_supersedes_and_nothing_continues(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, _ = await stopped(env)
        await say(env, sid, 'do something else', 'next')
        ended = env.authority.usage_holds.latest(sid)
        assert ended['resolution']['outcome'] == 'superseded'
        assert ended['resolution']['resolved_by'] == 'new_message'
        env.offset = 3601
        await usage_hold.tick(env.authority.usage_holds)
        await settle(env, sid)
        assert [t['payload']['text'] for t in env.turns] == [ASK, 'do something else']


@pytest.mark.asyncio
@pytest.mark.parametrize('how', ['dismiss', 'model_change'])
async def test_dismiss_or_a_hand_picked_model_ends_the_hold(tmp_path, monkeypatch, how):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        if how == 'dismiss':
            assert (await choose(env, hold, 'dismiss'))['outcome'] == 'accepted'
        else:
            row = env.store.sessions.get(sid)
            await env.viewer.mutate(SessionRef(env.authority.profile_id, sid), {
                'session_id': sid, 'request_id': 'pick', 'operation': 'model',
                'payload': {'model': OPUS, 'provider': 'claude-max'},
                'expected_revision': row.runtime_revision, 'expected_generation': row.runtime_generation})
        ended = env.authority.usage_holds.latest(sid)['resolution']
        assert ended['resolved_by'] == how
        assert ended['outcome'] == ('dismissed' if how == 'dismiss' else 'superseded')
        assert not continuations(env, sid)


@pytest.mark.asyncio
@pytest.mark.parametrize('failure', [RuntimeError('summary failed'), {'summary': {'aborted': True}}],
                         ids=['raised', 'aborted'])
async def test_failed_compaction_continues_in_exactly_one_linked_chat(tmp_path, monkeypatch, failure):
    async with gateway(tmp_path, monkeypatch) as env:
        env.compaction = failure
        sid, hold = await stopped(env)
        await choose(env, hold, 'switch:claude-max')
        await choose(env, hold, 'switch:claude-max')
        ended = env.authority.usage_holds.latest(sid)['resolution']
        assert ended['outcome'] == 'continued_in_new_chat' and ended['route'] == 'claude-max'
        new = ended['continued_session_id']
        await settle(env, new)
        assert new != sid and not continuations(env, sid) and len(continuations(env, new)) == 1
        text = env.turns[-1]['payload']['text']
        assert sid in text and 'Continue the work in this thread' in text and ASK in text
        assert any(h['phase'] == 'new_chat' for h in _holds_seen(env.frames))


@pytest.mark.asyncio
async def test_a_switch_that_cannot_start_is_offered_again(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)

        async def refuse(*args, **kwargs):
            raise AuthorityRefusal('model_resolution_failed')
        monkeypatch.setattr(session_mutations, '_mutate_session', refuse)
        await choose(env, hold, 'switch:claude-max')
        again = env.authority.usage_holds.latest(sid)
        assert again['state'] == 'offered' and again['error'] == 'Could not switch to Claude Max.'
        assert [o['id'] for o in again['options']][-1] == 'wait' and len(again['options']) == 3


@pytest.mark.asyncio
async def test_a_second_pick_after_a_failed_switch_really_switches(tmp_path, monkeypatch):
    """The first attempt changed the model and then failed; its receipts must not answer the second."""
    from gateway.usage_hold import switch
    async with gateway(tmp_path, monkeypatch, real_mutations=True) as env:
        sid, hold = await stopped(env)

        async def broken(*_):
            raise RuntimeError('simulated')
        monkeypatch.setattr(switch, '_compacted', broken)
        await choose(env, hold, 'switch:claude-max')
        again = env.authority.usage_holds.latest(sid)
        assert again['state'] == 'offered' and again['error']

        async def compacts(*_):
            return True
        monkeypatch.setattr(switch, '_compacted', compacts)
        await choose(env, hold, 'switch:fork-openai', 'tap-2')
        assert _pinned(env, sid) == ('fork-openai', 'gpt-6.3-astra')
        assert env.authority.usage_holds.latest(sid)['resolution']['route'] == 'fork-openai'
        assert len(continuations(env, sid)) == 1


@pytest.mark.asyncio
async def test_the_reset_after_a_failed_switch_continues_on_the_chats_own_subscription(tmp_path, monkeypatch):
    from gateway.usage_hold import switch
    async with gateway(tmp_path, monkeypatch, real_mutations=True) as env:
        sid, hold = await stopped(env)

        async def broken(*_):
            raise RuntimeError('simulated')
        monkeypatch.setattr(switch, '_compacted', broken)
        await choose(env, hold, 'switch:claude-max')
        assert _pinned(env, sid)[0] == 'claude-max'
        env.offset = 3601
        await usage_hold.tick(env.authority.usage_holds)
        await settle(env, sid)
        assert _pinned(env, sid) == ('claude-1', OPUS) and len(continuations(env, sid)) == 1


def _pinned(env, sid):
    from gateway.session_policy import restore_policy
    model = restore_policy(env.store.bindings.receipt(sid).policy).config()['model']
    return model['provider'], model['default']


@pytest.mark.asyncio
async def test_a_reset_that_cannot_continue_never_says_it_did(tmp_path, monkeypatch):
    from gateway.usage_hold import switch
    async with gateway(tmp_path, monkeypatch) as env:
        sid, _ = await stopped(env)
        admit = switch._admit_continuation

        def refuse(*_):
            raise AuthorityRefusal('invalid_params')
        monkeypatch.setattr(switch, '_admit_continuation', refuse)
        env.offset = 3601
        holds = env.authority.usage_holds
        await usage_hold.tick(holds)
        await settle(env, sid)
        failed = holds.latest(sid)
        assert failed['state'] == 'offered' and 'could not continue' in failed['error']
        assert all(h['state'] != 'resolved' for h in _holds_seen(env.frames)) and not continuations(env, sid)
        await usage_hold.tick(holds)
        await settle(env, sid)
        assert holds.latest(sid)['revision'] == failed['revision']  # not retried by itself
        monkeypatch.setattr(switch, '_admit_continuation', admit)
        await choose(env, failed, 'wait', 'again')
        await usage_hold.tick(holds)
        await settle(env, sid)
        assert holds.latest(sid)['resolution']['resolved_by'] == 'reset' and len(continuations(env, sid)) == 1


@pytest.mark.asyncio
async def test_a_stop_between_continuing_and_saying_so_does_not_continue_twice(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, _ = await stopped(env)
        holds, env.offset = env.authority.usage_holds, 3601
        edit = holds.edit_open

        def crash(session_id, hold_id, apply, **kwargs):
            if apply is state.continued:
                raise SystemError('stopped here')
            return edit(session_id, hold_id, apply, **kwargs)
        monkeypatch.setattr(holds, 'edit_open', crash)
        monkeypatch.setattr(holds, 'reoffer', lambda *a, **k: None)
        await usage_hold.tick(holds)
        await settle(env, sid)
        assert holds.latest(sid)['state'] == 'offered' and len(continuations(env, sid)) == 1
        await restart(env, 'second')
        ended = env.authority.usage_holds.latest(sid)
        assert ended['resolution']['resolved_by'] == 'reset'
        await usage_hold.tick(env.authority.usage_holds)
        env.authority._schedule(SessionRef(env.authority.profile_id, sid))
        await settle(env, sid)
        assert len(continuations(env, sid)) == 1 and len(env.turns) == 2


async def restart(env, instance):
    """The owner stops; a new one takes over the same store."""
    old = env.authority
    _stop_watch(old)
    for task in [*old.usage_holds.tasks.values(), *(live.task for live in old.sessions.values())]:
        if task and not task.done():
            task.cancel()
    env.runner.adapters.clear()  # a new process builds its own local adapter
    env.authority = await initialize_session_authority(
        env.runner, profile_id=old.profile_id, instance_id=instance, persistence=env.store)
    _stop_watch(env.authority)
    env.viewer = _client(env, env.frames)


@pytest.mark.asyncio
async def test_a_restart_while_waiting_re_arms_the_reset(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        await choose(env, hold, 'wait')
        await restart(env, 'second')
        kept = (await rpc(env.viewer, 'usage_hold.get', session_id=sid))['hold']
        assert kept['hold_id'] == hold['hold_id'] and kept['state'] == 'waiting'
        env.offset = 3601
        await usage_hold.tick(env.authority.usage_holds)
        await settle(env, sid)
        assert len(continuations(env, sid)) == 1 and len(env.turns) == 2


@pytest.mark.asyncio
@pytest.mark.parametrize('compaction', [{'summary': {'aborted': False}}, {'summary': {'aborted': True}}],
                         ids=['compacts', 'falls-back'])
async def test_a_restart_while_switching_finishes_once(tmp_path, monkeypatch, compaction):
    async with gateway(tmp_path, monkeypatch) as env:
        env.gate, env.compaction = asyncio.Event(), compaction
        sid, hold = await stopped(env)
        await choose_raw(env, hold, 'switch:claude-max', 'tap', env.viewer)
        await async_wait_until(lambda: any(m[0] == 'compress' for m in env.mutations), what='compaction')
        await restart(env, 'second')
        assert env.authority.usage_holds.latest(sid)['state'] == 'switching'
        env.gate = None
        await usage_hold.tick(env.authority.usage_holds)
        await settle(env, sid)
        await usage_hold.tick(env.authority.usage_holds)
        await settle(env, sid)
        ended = env.authority.usage_holds.latest(sid)['resolution']
        target = ended['continued_session_id'] or sid
        await settle(env, target)
        assert len(continuations(env, target)) == 1
        fallback = [t for t in env.turns if 'Continue the work in this thread' in t['payload']['text']]
        assert len(fallback) == (0 if compaction['summary']['aborted'] is False else 1)


@pytest.mark.asyncio
async def test_an_older_clients_retry_is_the_one_choice(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, _ = await stopped(env)
        retried = await rpc(env.viewer, 'prompt.retry_with', session_id=sid, route='claude-max',
                            model=OPUS, request_id='old-1')
        assert retried['route'] == 'claude-max'
        refused = await env.viewer.dispatch({'id': 2, 'method': 'prompt.retry_with', 'params': {
            'session_id': sid, 'route': 'fork-openai', 'model': 'gpt-6.3-astra', 'request_id': 'old-2'}})
        assert refused['error']['data']['reason'] == 'stale_generation'
        await settle(env, sid)
        ended = env.authority.usage_holds.latest(sid)
        assert ended['resolution']['outcome'] == 'continued' and ended['resolution']['resolved_by'] == 'choice'
        assert not continuations(env, sid) and len(env.turns) == 2


@pytest.mark.asyncio
async def test_an_older_clients_retry_is_refused_after_another_choice(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        env.gate = asyncio.Event()
        sid, hold = await stopped(env)
        await choose_raw(env, hold, 'switch:claude-max', 'tap', env.viewer)
        refused = await env.viewer.dispatch({'id': 2, 'method': 'prompt.retry_with', 'params': {
            'session_id': sid, 'route': 'fork-openai', 'model': 'gpt-6.3-astra', 'request_id': 'old'}})
        assert refused['error']['data']['reason'] == 'stale_generation'
        env.gate.set()
        await settle(env, sid)
        assert len(continuations(env, sid)) == 1


@pytest.mark.asyncio
async def test_resolved_holds_are_readable_for_seven_days(tmp_path, monkeypatch):
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        await choose(env, hold, 'dismiss')
        assert (await rpc(env.viewer, 'usage_hold.get', session_id=sid))['hold']['state'] == 'resolved'
        assert (await rpc(env.viewer, 'session.resume', session_id=sid))['usage_hold'] is None
        env.offset = 7 * 24 * 3600 + 60
        assert (await rpc(env.viewer, 'usage_hold.get', session_id=sid))['hold'] is None


@pytest.mark.asyncio
@pytest.mark.parametrize('summary', ['written', 'aborted'])
async def test_the_real_switch_and_compaction_commit(tmp_path, monkeypatch, summary):
    """Only the summary call is simulated: model commit, compaction commit and admission are real."""
    from agent.context_compressor import ContextCompressor

    def compress(compressor, messages, **_):
        if summary == 'aborted':
            compressor._last_compress_aborted = True
            return messages
        return [{'role': 'user', 'content': 'SUMMARY', '_compressed_summary': True}]
    monkeypatch.setattr(ContextCompressor, 'compress', compress)
    async with gateway(tmp_path, monkeypatch, real_mutations=True) as env:
        sid, hold = await stopped(env)
        env.store.admissions.admit(epoch=env.authority.epoch, principal_id=env.owner.subject, session_id=sid,
                                   request_id='queued', payload={'text': 'queued follow-up'}, gate=None)
        await choose(env, hold, 'switch:claude-max')
        ended = (await rpc(env.viewer, 'usage_hold.get', session_id=sid))['hold']
        # The new chat runs on its own, so only the order inside each chat is promised.
        await async_wait_until(lambda: len(env.turns) == 3, what='the continuation and the queued message')
        texts = env.ran[sid]
        history = env.store.messages.read_conversation(
            env.store.lineage.current_segments([sid]).get(sid, sid))
        assert env.store.bindings.receipt(sid).policy
        assert texts[0] == ASK and texts[-1] == 'queued follow-up'
        if summary == 'written':
            assert ended['resolution']['outcome'] == 'continued'
            assert len(texts) == 3 and texts[1].endswith(ASK) and len(continuations(env, sid)) == 1
            assert history[0].as_openai_message()['content'] == 'SUMMARY'
        else:
            assert ended['resolution']['outcome'] == 'continued_in_new_chat'
            new_id = ended['resolution']['continued_session_id']
            continued, = env.ran[new_id]
            assert new_id != sid and sid in continued and len(texts) == 2
            assert history[0].as_openai_message()['content'] == ASK


@pytest.mark.asyncio
async def test_machine_wakes_wait_while_a_hold_is_open(tmp_path, monkeypatch):
    from gateway import quota_hold
    async with gateway(tmp_path, monkeypatch) as env:
        sid, hold = await stopped(env)
        env.offset = 7200  # past the failed row's own reset: only the hold blocks now
        monkeypatch.setattr(quota_hold, '_now', lambda: time.time() + env.offset)
        assert quota_hold._blocked(env.authority, sid) is not None
        await choose(env, hold, 'dismiss')
        assert quota_hold._blocked(env.authority, sid) is None
