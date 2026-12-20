"""Shared Home identity and agent-result delivery through the canonical desktop gateway.

All stores, credentials and messages are synthetic. No agent/model is constructed.
"""
import asyncio
from dataclasses import replace
from types import SimpleNamespace

import pytest

from gateway.session_contract import SessionRef
from persistence.authority.vocabulary import HOME_SESSION_KEY
from persistence_assembly import close_stores_under
from tests.fixtures.storage_read import conversation, transcript_rows
from tests.fixtures.storage_seed import seed_messages, seed_session
from tests.gateway.test_session_end_delegations import _local as _local_fixture
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')


async def _local(tmp_path, monkeypatch):
    return await asyncio.wait_for(_local_fixture(tmp_path, monkeypatch), timeout=15)


@pytest.fixture(autouse=True)
def synthetic_owner(monkeypatch):
    monkeypatch.setattr('gateway.session_home.host_owner_subject', lambda: 'test-owner')
    # These fixtures control board observations explicitly and close their stores after each test.
    monkeypatch.setattr('gateway.session_project_manager_supervisor.start_supervisor', lambda authority: None)


def _viewer(authority, actor, frames):
    from gateway.session_controls import AuthorityConnection
    def write(frame):
        frames.append(frame)
        return True
    connection = AuthorityConnection(authority, SimpleNamespace(write=write), {'user_id': 'fixture'})
    connection.actor = replace(actor, transport_id=connection.actor.transport_id)
    return connection


async def _resume(viewer, candidate=''):
    reply = await asyncio.wait_for(viewer.dispatch({'id': 1, 'method': 'session.resume', 'params': {
        'home': True, 'session_id': candidate, 'include_inventory': False,
        'display_projection': True, 'display_only': True}}), timeout=10)
    assert 'result' in reply, reply
    return reply['result']


@pytest.mark.asyncio
async def test_two_clients_resolve_one_durable_home_and_read_identical_history(tmp_path, monkeypatch):
    _runner, authority, _, actor = await _local(tmp_path, monkeypatch)
    viewers = [_viewer(authority, actor, []) for _ in range(2)]
    try:
        first, second = await asyncio.gather(*(_resume(v) for v in viewers))
        sid = first['session_id']
        assert sid == second['session_id'] == authority.persistence.state_meta.get(HOME_SESSION_KEY)
        old = seed_session(authority.persistence, 'ordinary-empty-draft', 'gui')
        # The empty-draft sweep may run before Home has received its first message.
        authority.persistence.sessions.end(sid, 'ws_orphan_reap')
        authority.persistence.sessions.end(old, 'ws_orphan_reap')
        authority.persistence.maintenance.prune_empty_untitled_sessions(media_root=str(tmp_path))
        assert authority.persistence.sessions.get(sid) is not None
        assert authority.persistence.sessions.get(old) is None
        seed_messages(authority.persistence, sid, {'role': 'assistant', 'content': 'Review the synthetic build.'})
        reads = [await _resume(v, 'stale-local-id') for v in viewers]
        assert reads[0]['messages'] == reads[1]['messages']
        assert reads[0]['messages'][-1]['content'] == 'Review the synthetic build.'
        await viewers[0].close()
        reconnect = _viewer(authority, actor, [])
        viewers[0] = reconnect
        assert (await _resume(reconnect))['session_id'] == sid
        assert len(transcript_rows(authority.persistence, sid)) == 1
        # The fixed creation receipt and metadata survive loss of the live cache.
        from gateway.session_mutations import retire_live_sessions
        await asyncio.gather(*(v.close() for v in viewers))
        retire_live_sessions(authority, [sid])
        again = _viewer(authority, actor, [])
        viewers = [again]
        assert (await _resume(again))['session_id'] == sid
    finally:
        await asyncio.gather(*(v.close() for v in viewers))
        close_stores_under(tmp_path)


@pytest.mark.asyncio
async def test_first_existing_local_home_is_adopted_without_merging_losing_client_history(tmp_path, monkeypatch):
    from gateway.session_home import resolve
    from gateway.session_local import create_local_session
    _runner, authority, _, actor = await _local(tmp_path, monkeypatch)
    try:
        old = [create_local_session(authority, actor, {
            'source': 'gui', 'model': 'fixture', 'request_id': name, 'toolsets': []})
            for name in ('old-a', 'old-b')]
        for ref, text in zip(old, ('history A', 'history B')):
            seed_messages(authority.persistence, ref.session_id, {'role': 'user', 'content': text})
        assert (await resolve(authority, actor, old[0].session_id)).session_id == old[0].session_id
        assert (await resolve(authority, actor, old[1].session_id)).session_id == old[0].session_id
        assert [m['content'] for m in conversation(authority.persistence, old[0].session_id)] == ['history A']
        assert [m['content'] for m in conversation(authority.persistence, old[1].session_id)] == ['history B']
    finally:
        close_stores_under(tmp_path)


@pytest.mark.asyncio
async def test_home_profiles_have_independent_identity_and_reject_foreign_actor(tmp_path, monkeypatch):
    from gateway.session_home import resolve
    from persistence.core.errors import AuthorityRefusal
    homes = [tmp_path / 'a', tmp_path / 'b']
    authorities = []
    try:
        for home in homes:
            home.mkdir()
            _, authority, _, actor = await _local(home, monkeypatch)
            # Production uses the resolved home as profile identity; bind both explicitly.
            authority.profile_id = str(home)
            actor = replace(actor, profile_id=str(home))
            authorities.append((authority, actor))
            ref = await resolve(authority, actor)
            seed_messages(authority.persistence, ref.session_id, {'role': 'assistant', 'content': home.name})
        first, second = [await resolve(a, actor) for a, actor in authorities]
        assert first.session_id != second.session_id
        with pytest.raises(AuthorityRefusal, match='profile_mismatch'):
            await resolve(authorities[1][0], authorities[0][1])
        assert conversation(authorities[0][0].persistence, first.session_id)[-1]['content'] == 'a'
        assert conversation(authorities[1][0].persistence, second.session_id)[-1]['content'] == 'b'
    finally:
        for home in homes:
            close_stores_under(home)


@pytest.mark.asyncio
async def test_agent_attention_uses_fifo_assistant_history_and_notifies_both_viewers_once(tmp_path, monkeypatch):
    from cron import executions, jobs, scheduler
    from gateway.session_home import admit_attention
    runner, authority, _, actor = await _local(tmp_path, monkeypatch)
    frames = [[], []]
    viewers = [_viewer(authority, actor, sink) for sink in frames]
    try:
        sid = (await _resume(viewers[0]))['session_id']
        await _resume(viewers[1])
        # A finished result is not another model prompt, even with active viewers.
        async def unexpected_model(event):
            pytest.fail('Home attention invoked a model')
        runner._handle_message = unexpected_model
        text = 'Packaging check needs review.'
        monkeypatch.setattr(scheduler, 'run_job', lambda job, **kw: (True, 'audit', text, None))
        job = jobs.create_job(prompt='synthetic review', schedule='every 1h', deliver='local')
        await asyncio.to_thread(scheduler.run_one_job, job)
        execution = executions.latest_execution(job['id'])
        await asyncio.to_thread(scheduler.drain_delivery_queue, {}, None)
        assert await admit_attention(authority, {**job, 'execution_id': execution['id']}, text)
        assert not (await _resume(viewers[1]))['pending']
        await authority._drain(SessionRef(authority.profile_id, sid))
        rows = transcript_rows(authority.persistence, sid)
        assert [(row['role'], row['content']) for row in rows] == [
            ('assistant', 'Packaging check needs review.')]
        def received(sink):
            return any(frame.get('params', {}).get('type') == 'session.updated'
                       and frame['params']['payload'].get('transcript_changed') for frame in sink)
        await async_wait_until(lambda: all(received(sink) for sink in frames),
                               timeout=5, what='both viewers received the transcript update')
        for v in viewers:
            shown = (await _resume(v))['display_messages'][-1]
            assert shown['role'] == 'assistant'
            assert (shown.get('text') or shown.get('content')) == text
        assert len(transcript_rows(authority.persistence, sid)) == 1
        # Exercise the ordinary reply admission, with a synthetic turn handler.
        seen = []
        async def reply(event):
            last = conversation(authority.persistence, sid)[-1]
            seen.append((event.text, last['role'], last['content']))
            return 'Synthetic reply.'
        runner._handle_message = reply
        submitted = await viewers[0].dispatch({'id': 2, 'method': 'prompt.submit', 'params': {
            'session_id': sid, 'input_id': 'reply-on-home', 'text': 'Can you help review it?'}})
        assert 'result' in submitted, submitted
        await authority._drain(SessionRef(authority.profile_id, sid))
        assert seen == [('Can you help review it?', 'assistant', text)]
    finally:
        await asyncio.gather(*(v.close() for v in viewers))
        close_stores_under(tmp_path)


@pytest.mark.asyncio
async def test_home_reset_and_real_owner_restart_keep_the_logical_identity(tmp_path, monkeypatch):
    from gateway.session_home import admit_attention
    from tests.gateway.test_unviewed_completion_notes import _restart
    _runner, authority, _, actor = await _local(tmp_path, monkeypatch)
    actor = replace(actor, capabilities=actor.capabilities | {'session:control'})
    viewer = _viewer(authority, actor, [])
    try:
        before = await _resume(viewer)
        sid = before['session_id']
        seed_messages(authority.persistence, sid, {'role': 'assistant', 'content': 'History before reset.'})
        fire = {'execution_id': 'home-ack-lost-before-reset'}
        text = 'The release check needs review.'
        assert await admit_attention(authority, fire, text)
        await authority._drain(SessionRef(authority.profile_id, sid))
        before = await _resume(viewer)
        reset = await viewer.dispatch({'id': 2, 'method': 'session.mutate', 'params': {
            'session_id': sid, 'operation': 'reset', 'payload': {}, 'request_id': 'synthetic-reset',
            'expected_revision': before['revision'], 'expected_generation': before['execution_generation']}})
        assert 'result' in reset, reset
        assert reset['result']['target_session_id'] != sid
        assert (await _resume(viewer))['session_id'] == sid
        assert authority.persistence.state_meta.get(HOME_SESSION_KEY) == sid
        # Reset starts a new physical transcript and preserves the old one.
        assert [row['content'] for row in transcript_rows(authority.persistence, sid)] == [
            'History before reset.', text]
        await viewer.close()
        _runner, authority = await _restart(tmp_path, monkeypatch, authority)
        viewer = _viewer(authority, actor, [])
        assert (await _resume(viewer, 'stale-other-client-home'))['session_id'] == sid
        assert await admit_attention(authority, fire, text)
        await authority._drain(SessionRef(authority.profile_id, sid))
        assert not transcript_rows(authority.persistence, reset['result']['target_session_id'])
    finally:
        await viewer.close()
        close_stores_under(tmp_path)


@pytest.mark.asyncio
@pytest.mark.parametrize('append_before_restart', [False, True], ids=['before-append', 'after-append'])
async def test_home_recovers_a_claimed_cron_send_and_a_claimed_note(tmp_path, monkeypatch, append_before_restart):
    from cron import delivery_queue, jobs, scheduler
    from gateway.session_authority import admission_row
    from gateway.session_completion_notes import note_if_unviewed
    from gateway.session_home import resolve
    from tests.gateway.test_unviewed_completion_notes import _restart

    _, authority, _, actor = await _local(tmp_path, monkeypatch)
    try:
        ref = await resolve(authority, actor)
        text = 'The packaging check needs review.'
        job = jobs.create_job(prompt='synthetic review', schedule='every 1h', deliver='local')
        job.update(execution_id='interrupted-fire', _home_attention=text)
        delivery_queue.enqueue(job['execution_id'], job, text)
        claimed = delivery_queue.claim_next(execution_id=job['execution_id'])
        assert claimed['status'] == 'delivering'
        delivery_queue._ACTIVE_DELIVERIES.discard(job['execution_id'])
        with delivery_queue._transaction() as conn:
            conn.execute("UPDATE deliveries SET owner_process_id='replaced-owner', owner_pid=999999 "
                         "WHERE execution_id=?", (job['execution_id'],))
        assert not authority.persistence.admissions.list(session_id=ref.session_id)

        _, authority = await _restart(tmp_path, monkeypatch, authority)
        await asyncio.to_thread(scheduler.drain_delivery_queue, {}, None)
        external = delivery_queue.get_status(job['execution_id'])
        assert external['status'] == 'unknown' and 'Gateway exited' in external['error']
        row = authority.persistence.admissions.claim(epoch=authority.epoch, session_id=ref.session_id)
        assert row.status == 'started'
        if append_before_restart:
            await note_if_unviewed(authority, ref, admission_row(row))
        assert len(transcript_rows(authority.persistence, ref.session_id)) == int(append_before_restart)

        _, authority = await _restart(tmp_path, monkeypatch, authority)
        await authority._drain(ref)
        await asyncio.to_thread(scheduler.drain_delivery_queue, {}, None)
        rows = transcript_rows(authority.persistence, ref.session_id)
        assert [(entry['role'], entry['content']) for entry in rows] == [('assistant', text)]
        settled = authority.persistence.admissions.get(admission_id=row.admission_id)
        assert settled.status == 'terminal' and settled.outcome == 'completed'
    finally:
        close_stores_under(tmp_path)


@pytest.mark.asyncio
async def test_explicit_delete_of_home_tip_preserves_resolution_and_history(tmp_path, monkeypatch, capsys):
    from hermes_cli.sessions_cmd import _cmd_delete

    _, authority, _, actor = await _local(tmp_path, monkeypatch)
    actor = replace(actor, capabilities=actor.capabilities | {'session:control'})
    viewer = _viewer(authority, actor, [])
    try:
        before = await _resume(viewer)
        sid = before['session_id']
        assert not authority.persistence.sessions.delete_if_empty(sid, media_root=str(tmp_path))
        seed_messages(authority.persistence, sid, {'role': 'assistant', 'content': 'Keep this history.'})
        reset = await viewer.dispatch({'id': 2, 'method': 'session.mutate', 'params': {
            'session_id': sid, 'operation': 'reset', 'payload': {}, 'request_id': 'reset-home-for-delete',
            'expected_revision': before['revision'], 'expected_generation': before['execution_generation']}})
        tip = reset['result']['target_session_id']
        assert not authority.persistence.sessions.delete_if_empty(tip, media_root=str(tmp_path))

        args = SimpleNamespace(session_id=tip, yes=True)
        assert _cmd_delete(args, persistence=authority.persistence) == 1
        captured = capsys.readouterr()
        assert 'Use /reset' in captured.out + captured.err
        assert authority.persistence.sessions.get(tip) is not None
        assert transcript_rows(authority.persistence, sid)[-1]['content'] == 'Keep this history.'
        assert (await _resume(viewer, 'stale-local-id'))['session_id'] == sid
    finally:
        await viewer.close()
        close_stores_under(tmp_path)


@pytest.mark.asyncio
async def test_home_refuses_project_assignment_by_logical_reset_and_compressed_ids(tmp_path, monkeypatch):
    from hermes_cli import projects_db
    from persistence.conversation.lineage import CompressionChild
    from persistence.conversation.messages import NewMessage

    _, authority, ordinary, actor = await _local(tmp_path, monkeypatch)
    actor = replace(actor, capabilities=actor.capabilities | {'session:control'})
    viewer = _viewer(authority, actor, [])
    with projects_db.connect_closing(tmp_path / 'projects.db') as db:
        pid = projects_db.create_project(db, name='Packaging')
    store = authority.persistence

    async def dispatch(method, **params):
        return await viewer.dispatch({'id': 2, 'method': method, 'params': params})

    try:
        before = await _resume(viewer)
        home = before['session_id']
        reset = await dispatch('session.mutate', session_id=home, operation='reset', payload={},
                               request_id='reset-home-for-project', expected_revision=before['revision'],
                               expected_generation=before['execution_generation'])
        assert 'result' in reset, reset
        tip = reset['result']['target_session_id']
        assert store.sessions.get(tip).project_id == ''
        compressed = 'home-compression-tip'
        store.lineage.publish_compression_child(
            tip, CompressionChild(session_id=compressed, source='gui'),
            (NewMessage(role='assistant', content='Synthetic summary'),), require_compression_lease=False)

        for sid in (home, tip, compressed):
            denied = await dispatch('session.set_project', session_id=sid, project_id=pid)
            assert denied['error']['data']['reason'] == 'invalid_project', denied
            auto = await dispatch('session.mutate', session_id=sid, operation='sidebar',
                                  payload={'project_membership': {'state': 'auto'}},
                                  request_id=f'auto-project-{sid}', expected_revision=store.sessions.get(sid).runtime_revision)
            assert auto['error']['data']['reason'] == 'invalid_project', auto
            assert store.sessions.get(sid).project_id == ''

        assigned = await dispatch('session.set_project', session_id=ordinary.session_id, project_id=pid)
        assert assigned['result']['project']['id'] == pid
    finally:
        await viewer.close()
        close_stores_under(tmp_path)
