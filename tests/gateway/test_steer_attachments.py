"""steer-attachments-v1 on the canonical owner. A steer reaches the running agent as text only
(``AIAgent.steer``), so a steer with attachments delivers its text now and admits the same text with
its attachments as the next queued prompt; ``prompt.steer_queued`` on a queued row with attachments
steers its text and leaves the row queued. No attachment is ever dropped, unknown keys are refused."""
import asyncio
from dataclasses import asdict

import pytest

from gateway.session_queued_controls import queued_controls
from tests.gateway.test_prompt_queued_controls import Turn, _call, _connection, _ledger, interactive
from tests.gateway.test_session_authority_cancel_settlement import ACTOR, REF, _authority, _submit

# A 1x1 PNG.
PNG = bytes.fromhex('89504e470d0a1a0a0000000d4948445200000001000000010806000000'
                    '1f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082')


def _staged(name='shot.png'):
    from gateway.platforms.base import get_image_cache_dir
    path = get_image_cache_dir() / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(PNG)
    return {'path': str(path), 'mime': 'image/png'}


def _row(authority, request_id):
    from gateway.session_authority import admission_row
    record = next(row for row in authority.persistence.admissions.list(session_id='s', pending_only=False)
                  if row.request_id == request_id)
    return admission_row(record)


async def _running(authority, monkeypatch):
    turn = Turn(monkeypatch)
    await _submit(authority, 'running')
    await asyncio.wait_for(turn.claimed.wait(), 30)
    return turn, authority._handle(REF).execution_generation


@pytest.mark.asyncio
async def test_steer_with_attachments_steers_the_text_and_queues_it_with_the_images(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        image = _staged()
        reply = await _call(conn, 'session.steer', execution_generation=generation, text='look at this',
                            attachments=[image], submission_id='steer-att-1')
        assert 'error' not in reply, reply
        result = reply['result']
        assert (result['status'], result['attachments_queued']) == ('queued', True), result
        assert turn.agent.steers == ['look at this']
        queued = _row(authority, 'steer-att-1')
        assert result['admission_id'] == queued['admission_id']
        assert (queued['status'], queued['payload']['text']) == ('queued', 'look at this')
        assert queued['payload']['attachments_v1']['media_types'] == ['image/png']
        assert len(queued['payload']['attachments_v1']['media']) == 1

        turn.release.set()
        await asyncio.wait_for(authority.sessions['s'].task, 30)
    # The attachments reached the model as the next turn's prompt, with the steering text.
    assert turn.ran == ['running', 'look at this']
    assert _ledger(authority.persistence) == [('running', 'terminal', 'completed'),
                                             ('steer-att-1', 'terminal', 'completed')]


@pytest.mark.asyncio
@pytest.mark.parametrize('extra', [
    {'bogus': 1},  # unknown keys are still refused
    {'attachments': [{'path': '/etc/passwd', 'mime': 'image/png'}]},  # not a staged image
    {'attachments': [{'path': 'x', 'mime': 'image/png', 'name': 'x'}]},  # not prompt.submit's shape
    {'attachments': []},  # prompt.submit refuses an empty list too
])
async def test_a_malformed_steer_is_refused_before_any_text_is_steered_or_queued(tmp_path, monkeypatch, extra):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        reply = await _call(conn, 'session.steer', execution_generation=generation, text='hi', **extra)
        assert reply['error']['data']['reason'] == 'invalid_params', reply
        assert turn.agent.steers == []
        assert [row[0] for row in _ledger(authority.persistence)] == ['running']
        turn.release.set()
        await asyncio.wait_for(authority.sessions['s'].task, 30)


@pytest.mark.asyncio
async def test_redirect_takes_no_attachments(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        reply = await _call(_connection(authority), 'session.redirect', execution_generation=generation,
                            text='hi', attachments=[_staged()])
        assert reply['error']['data']['reason'] == 'invalid_params', reply
        turn.release.set()
        await asyncio.wait_for(authority.sessions['s'].task, 30)


@pytest.mark.asyncio
async def test_a_plain_steer_is_unchanged(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        reply = await _call(_connection(authority), 'session.steer', execution_generation=generation, text='go on')
        assert reply['result']['status'] == 'queued' and 'attachments_queued' not in reply['result'], reply
        assert turn.agent.steers == ['go on']
        assert [row[0] for row in _ledger(authority.persistence)] == ['running']
        turn.release.set()
        await asyncio.wait_for(authority.sessions['s'].task, 30)


@pytest.mark.asyncio
async def test_steer_queued_with_attachments_steers_the_text_and_keeps_the_row_queued(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, _ = await _running(authority, monkeypatch)
        from gateway.session_contract import Submission
        queued = await authority.submit(ACTOR, Submission(request_id='with-image', ref=REF, intent='queue',
                                                          payload={'text': 'see image', 'attachments': [_staged()]}))
        assert queued_controls(authority, _row(authority, 'with-image')) == ['steer']
        conn = _connection(authority)
        reply = await _call(conn, 'prompt.steer_queued', admission_id=queued.admission_id)
        assert 'error' not in reply, reply
        assert (reply['result']['status'], reply['result']['attachments_queued']) == ('queued', True), reply
        assert turn.agent.steers == ['see image']
        # A retry steers nothing twice.
        again = await _call(conn, 'prompt.steer_queued', admission_id=queued.admission_id)
        assert again['result'] == reply['result'] and turn.agent.steers == ['see image'], again

        turn.release.set()
        await asyncio.wait_for(authority.sessions['s'].task, 30)
    assert turn.ran == ['running', 'see image']
    assert _ledger(authority.persistence) == [('running', 'terminal', 'completed'),
                                             ('with-image', 'terminal', 'completed')]
