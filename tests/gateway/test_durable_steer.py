"""durable-steer-v1 (docs/delivery-contract.md, section 4): a steer that carries a ``submission_id`` is
saved before it is acknowledged, reaches the chat once however often it is retried, and becomes the next
turn when the running one cannot take it."""
import asyncio

import pytest

from tests.gateway.test_prompt_queued_controls import Turn, _call, _connection, _ledger, interactive
from tests.gateway.test_session_authority_cancel_settlement import REF, _authority, _submit


async def _running(authority, monkeypatch):
    turn = Turn(monkeypatch)
    await _submit(authority, 'running')
    await asyncio.wait_for(turn.claimed.wait(), 30)
    return turn, authority._handle(REF).execution_generation


async def _finish(authority, turn):
    turn.release.set()
    await asyncio.wait_for(authority.sessions['s'].task, 30)


@pytest.mark.asyncio
async def test_an_identified_steer_is_saved_and_a_retry_steers_nothing_twice(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        steer = {'execution_generation': generation, 'text': 'go left', 'submission_id': 'steer-1'}
        first = await _call(conn, 'session.steer', **steer)
        assert 'error' not in first, first
        assert (first['result']['status'], first['result']['disposition']) == ('queued', 'steered'), first
        # The lost-reply case: the same id again, from a new connection.
        again = await _call(_connection(authority), 'session.steer', **steer)
        assert again['result']['admission_id'] == first['result']['admission_id'], again
        assert turn.agent.steers == ['go left']
        await _finish(authority, turn)
    assert turn.ran == ['running']
    assert _ledger(authority.persistence) == [('running', 'terminal', 'completed'), ('steer-1', 'terminal', 'steered')]


@pytest.mark.asyncio
async def test_a_stale_generation_makes_an_identified_steer_the_next_turn(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        reply = await _call(_connection(authority), 'session.steer', execution_generation=generation + 5,
                            text='late', submission_id='steer-late')
        assert 'error' not in reply, reply
        assert reply['result']['disposition'] == 'next_turn', reply
        assert turn.agent.steers == []
        await _finish(authority, turn)
    assert turn.ran == ['running', 'late']


@pytest.mark.asyncio
async def test_an_identified_steer_to_an_idle_chat_runs_as_a_turn(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    turn = Turn(monkeypatch)
    turn.release.set()
    with db:
        reply = await _call(_connection(authority), 'session.steer', execution_generation=1,
                            text='anyone there', submission_id='steer-idle')
        assert 'error' not in reply, reply
        assert reply['result']['disposition'] == 'next_turn', reply
        await asyncio.wait_for(turn.claimed.wait(), 30)
        await asyncio.wait_for(authority.sessions['s'].task, 30)
    assert turn.ran == ['anyone there']


@pytest.mark.asyncio
async def test_one_id_never_names_two_steers(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        await _call(conn, 'session.steer', execution_generation=generation, text='one', submission_id='same')
        clash = await _call(conn, 'session.steer', execution_generation=generation, text='two', submission_id='same')
        assert clash['error']['data']['reason'] == 'admission_conflict', clash
        assert turn.agent.steers == ['one']
        await _finish(authority, turn)


@pytest.mark.asyncio
async def test_a_retried_steer_with_an_image_steers_its_text_once(tmp_path, monkeypatch):
    from tests.gateway.test_steer_attachments import _staged
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        steer = {'execution_generation': generation, 'text': 'see this', 'submission_id': 'img',
                 'attachments': [_staged()]}
        first = await _call(_connection(authority), 'session.steer', **steer)
        again = await _call(_connection(authority), 'session.steer', **steer)
        assert first['result']['attachments_queued'] is True, first
        assert again['result']['admission_id'] == first['result']['admission_id'], again
        assert turn.agent.steers == ['see this']
        await _finish(authority, turn)
    assert turn.ran == ['running', 'see this']
