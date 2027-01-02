"""A person's message is handled by the turn that is running when it arrives, once, whatever the client
knew about that turn. A message that misses the turn is the next one, ahead of queued automation."""
import asyncio
from pathlib import Path
import threading

import pytest

from tests.waiting import async_wait_until

from gateway import session_finite
from tests.gateway.test_prompt_queued_controls import _call, _connection, _ledger, interactive
from tests.gateway.test_prompt_queued_transfer import BufferedAgent
from tests.gateway.test_session_authority_cancel_settlement import REF, _authority, _submit
from tests.gateway.test_steer_attachments import _row, _running, _staged


async def _finish(authority, turn):
    turn.release.set()
    await asyncio.wait_for(authority.sessions['s'].task, 30)


async def _sent_or_waiting(authority, sending):
    """Until *sending* finished (it passed the earlier message) or waits for the one before it."""
    live, = authority.sessions.values()
    await async_wait_until(lambda: sending.done() or live.join_lock._waiters, what='the later message arrives')


@pytest.mark.asyncio
@pytest.mark.parametrize('method', ['session.steer', 'prompt.submit'])
async def test_a_picture_message_joins_the_running_turn_and_never_runs_again(tmp_path, monkeypatch, method):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        extra = {'execution_generation': generation} if method == 'session.steer' else {}
        reply = await _call(_connection(authority), method, text='look at this', attachments=[_staged()],
                            submission_id='picture', **extra)
        assert 'error' not in reply, reply
        assert turn.agent.steers == ['look at this'] and len(turn.agent.images) == 1
        await _finish(authority, turn)
    assert turn.ran == ['running']
    assert _ledger(authority.persistence) == [('running', 'terminal', 'completed'), ('picture', 'terminal', 'steered')]


@pytest.mark.asyncio
async def test_a_message_that_names_no_turn_joins_the_running_one(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, _ = await _running(authority, monkeypatch)
        await _call(_connection(authority), 'prompt.submit', text='also this', input_id='plain')
        assert turn.agent.steers == ['also this']
        await _finish(authority, turn)
    assert turn.ran == ['running']


@pytest.mark.asyncio
async def test_a_message_for_the_turn_that_just_ended_joins_the_one_now_running(tmp_path, monkeypatch):
    """The turn boundary: the client still names the previous turn."""
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        reply = await _call(_connection(authority), 'session.steer', execution_generation=generation - 1,
                            text='never queue me', submission_id='late')
        assert reply['result']['disposition'] == 'steered', reply
        assert turn.agent.steers == ['never queue me']
        await _finish(authority, turn)
    assert turn.ran == ['running']


@pytest.mark.asyncio
async def test_an_explicit_queue_choice_still_queues(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, _ = await _running(authority, monkeypatch)
        await _call(_connection(authority), 'prompt.submit', text='later', input_id='later', queued=True)
        assert turn.agent.steers == []
        assert _row(authority, 'later')['status'] == 'queued'
        await _finish(authority, turn)
    assert turn.ran == ['running', 'later']


@pytest.mark.asyncio
async def test_messages_between_turns_run_before_queued_automation_in_the_order_sent(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    monkeypatch.setattr(authority, '_schedule', lambda ref: None)
    with db:
        for number in (1, 2):
            authority.persistence.admissions.admit(
                epoch=authority.epoch, principal_id='automation:s', session_id='s', request_id=f'auto-{number}',
                payload={'text': f'auto {number}', 'local_automation_v1': {}})
        conn = _connection(authority)
        for number in (1, 2):
            await _call(conn, 'prompt.submit', text=f'mine {number}', input_id=f'mine-{number}')
        assert [row[0] for row in _ledger(authority.persistence)] == ['mine-1', 'mine-2', 'auto-1', 'auto-2']


@pytest.mark.asyncio
async def test_an_exact_retry_of_a_joined_message_is_not_delivered_twice(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, _ = await _running(authority, monkeypatch)
        conn = _connection(authority)
        for _ in range(2):
            await _call(conn, 'prompt.submit', text='once', input_id='once')
        assert turn.agent.steers == ['once']
        await _finish(authority, turn)
        await _call(conn, 'prompt.submit', text='once', input_id='once')
    assert turn.ran == ['running']


@pytest.mark.asyncio
async def test_a_client_that_disconnects_mid_send_loses_neither_its_message_nor_the_order(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    committing, commit = threading.Event(), threading.Event()
    admissions = type(authority.persistence.admissions)
    steer = admissions.steer

    def slow(self, **kwargs):
        committed = steer(self, **kwargs)
        committing.set()
        commit.wait(20)
        return committed

    with db:
        turn, _ = await _running(authority, monkeypatch)
        conn = _connection(authority)
        monkeypatch.setattr(admissions, 'steer', slow)
        first = asyncio.create_task(_call(conn, 'prompt.submit', text='first', input_id='first'))
        await asyncio.to_thread(committing.wait, 20)
        monkeypatch.setattr(admissions, 'steer', steer)
        first.cancel()
        second = asyncio.create_task(_call(conn, 'prompt.submit', text='second', input_id='second'))
        await _sent_or_waiting(authority, second)
        commit.set()
        await second
        assert turn.agent.steers == ['first', 'second']
        await _finish(authority, turn)
    assert turn.ran == ['running']


@pytest.mark.asyncio
async def test_a_picture_retry_answers_after_its_staged_file_is_gone(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn, staged = _connection(authority), _staged()
        send = dict(execution_generation=generation, text='look', submission_id='picture', attachments=[staged])
        sent = await _call(conn, 'session.steer', **send)
        Path(staged['path']).unlink()
        again = await _call(conn, 'session.steer', **send)
        assert again.get('result', again).get('admission_id') == sent['result']['admission_id'], again
        assert turn.agent.steers == ['look']
        await _finish(authority, turn)


@pytest.mark.asyncio
async def test_a_message_still_being_prepared_is_not_passed_by_a_later_one(tmp_path, monkeypatch):
    from gateway import session_assist
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    preparing, prepared, prepare = asyncio.Event(), asyncio.Event(), session_assist.prepare_submit

    async def slow(connection, ref, params):
        if params['text'] == 'first':
            preparing.set()
            await prepared.wait()
        return await prepare(connection, ref, params)

    monkeypatch.setattr(session_assist, 'prepare_submit', slow)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        first = asyncio.create_task(_call(conn, 'prompt.submit', text='first', input_id='first'))
        await asyncio.wait_for(preparing.wait(), 20)
        second = asyncio.create_task(_call(conn, 'session.steer', text='second', submission_id='second',
                                           execution_generation=generation))
        await _sent_or_waiting(authority, second)
        prepared.set()
        await asyncio.gather(first, second)
        assert turn.agent.steers == ['first', 'second']
        await _finish(authority, turn)


@pytest.mark.asyncio
async def test_a_steer_without_an_id_stays_behind_a_message_waiting_for_the_turns_agent(tmp_path, monkeypatch):
    """The turn is still building its agent, and an older app sends steers without a submission id."""
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    agent, claimed, build, release = BufferedAgent(), asyncio.Event(), asyncio.Event(), asyncio.Event()

    async def execute(authority, ref, row):
        claimed.set()
        await asyncio.wait_for(build.wait(), 30)
        authority.adopt_agent(ref.session_id, row['generation'], agent)
        await asyncio.wait_for(release.wait(), 30)
        agent._drain_pending_steer()
        return 'done'

    monkeypatch.setattr(session_finite, 'execute_finite_admission', execute)
    with db:
        await _submit(authority, 'running')
        await asyncio.wait_for(claimed.wait(), 30)
        generation, conn = authority._handle(REF).execution_generation, _connection(authority)
        for method, text, extra in (('session.steer', 'first', {'execution_generation': generation}),
                                    ('prompt.submit', 'second', {'input_id': 'second'}),
                                    ('session.steer', 'third', {'execution_generation': generation})):
            reply = await _call(conn, method, text=text, **extra)
            assert 'error' not in reply, reply
        build.set()
        await async_wait_until(lambda: (agent._pending_steer or '').count('\n') == 2, what='every message joins')
        assert agent._pending_steer == 'first\nsecond\nthird'
        release.set()
        await asyncio.wait_for(authority.sessions['s'].task, 30)


@pytest.mark.asyncio
async def test_a_picture_the_ending_turn_never_read_is_the_next_turn_once(tmp_path, monkeypatch):
    """Sent while the model wrote its last words: no tool batch follows, so nothing drained it."""
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, _ = await _running(authority, monkeypatch)
        joined, steer = [], turn.agent.steer
        monkeypatch.setattr(turn.agent, 'steer', lambda text, images=(), ticket=None: joined.append(ticket) or steer(text, images))
        monkeypatch.setattr(turn.agent, 'withdraw_steer', joined.__contains__, raising=False)
        await _call(_connection(authority), 'prompt.submit', text='look', input_id='look', attachments=[_staged()])
        await _finish(authority, turn)
    assert turn.ran == ['running', 'look']
    assert _row(authority, 'look')['outcome'] == 'completed'
