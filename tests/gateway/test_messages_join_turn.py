"""A person's message is handled by the turn that is running when it arrives, once, whatever the client
knew about that turn. A message that misses the turn is the next one, ahead of queued automation."""
import asyncio

import pytest

from tests.gateway.test_prompt_queued_controls import _call, _connection, _ledger, interactive
from tests.gateway.test_session_authority_cancel_settlement import REF, _authority, _submit
from tests.gateway.test_steer_attachments import _row, _running, _staged


async def _finish(authority, turn):
    turn.release.set()
    await asyncio.wait_for(authority.sessions['s'].task, 30)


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
