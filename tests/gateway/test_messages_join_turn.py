"""A person's message is handled by the turn that is running when it arrives, once, whatever the client
knew about that turn. A message that misses the turn is the next one, ahead of queued automation."""
import asyncio
from pathlib import Path
import threading

import pytest

from tests.fixtures.storage_seed import seed_messages
from tests.waiting import async_wait_until

from gateway import session_finite
from tests.gateway.test_prompt_queued_controls import Turn, _call, _connection, _ledger, interactive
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
        turn, generation = await _running(authority, monkeypatch)
        sent = await _call(_connection(authority), 'prompt.submit', text='also this', input_id='plain')
        assert turn.agent.steers == ['also this']
        shown = authority._pending_receipt(_row(authority, 'plain'))
        assert (sent['result']['status'], sent['result']['execution_generation']) == ('started', generation)
        assert (shown.steering, shown.execution_generation) == (True, generation), 'the turn it joined'
        await _finish(authority, turn)
    assert turn.ran == ['running']


@pytest.mark.asyncio
async def test_a_message_sent_before_the_agent_exists_names_its_turn_once_it_joins(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        agent = authority.adopted.pop('s')
        sent = await _call(_connection(authority), 'prompt.submit', text='early', input_id='early')
        shown = authority._pending_receipt(_row(authority, 'early'))
        assert (sent['result']['status'], sent['result']['execution_generation']) == ('queued', None)
        assert (bool(shown.steering), shown.execution_generation) == (False, None)
        authority.adopted['s'] = agent
        await async_wait_until(lambda: turn.agent.steers == ['early'], what='it joins')
        await async_wait_until(lambda: authority._pending_receipt(_row(authority, 'early')).steering, what='its row says so')
        assert authority._pending_receipt(_row(authority, 'early')).execution_generation == generation
        await _finish(authority, turn)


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
        monkeypatch.setattr(turn.agent, 'steer', lambda text, images=(), ticket=None, submission_id=None: joined.append(ticket) or steer(text, images))
        monkeypatch.setattr(turn.agent, 'withdraw_steer', joined.__contains__, raising=False)
        await _call(_connection(authority), 'prompt.submit', text='look', input_id='look', attachments=[_staged()])
        await _finish(authority, turn)
    assert turn.ran == ['running', 'look']
    assert _row(authority, 'look')['outcome'] == 'completed'


@pytest.mark.parametrize('audience, joins', [('main', True), ('conclave', False)])
def test_only_a_conclave_message_keeps_its_own_turn(audience, joins):
    """A client names the main chat's audience too: that alone must not queue the message."""
    from gateway.session_queued_controls import joins_running
    assert joins_running({'text': 'hi', 'audience': audience}) is joins


@pytest.mark.asyncio
async def test_a_steer_without_an_id_never_joins_a_turn_it_did_not_name(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        async with authority.sessions['s'].join_lock:  # an earlier message is still being prepared
            reply = await asyncio.wait_for(_call(_connection(authority), 'session.steer', text='for the old turn',
                                                 execution_generation=generation - 1), 10)
        assert 'error' in reply, reply
        assert turn.agent.steers == []
        await _finish(authority, turn)
    assert turn.ran == ['running']


@pytest.mark.asyncio
async def test_a_queued_picture_shows_its_attachment_to_every_client(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, _ = await _running(authority, monkeypatch)
        await _call(_connection(authority), 'prompt.submit', text='later', input_id='later', queued=True,
                    attachments=[_staged()])
        (shown,) = authority._pending_receipt(_row(authority, 'later')).attachments
        assert shown['mime'] == 'image/png' and Path(shown['path']).is_file()
        await _finish(authority, turn)


@pytest.mark.asyncio
@pytest.mark.parametrize('picture_left, continued', [(True, False), (False, False), (True, True)])
async def test_a_lost_message_can_be_sent_again_from_its_notice(tmp_path, monkeypatch, picture_left, continued):
    """The notice names the message, its full text and its pictures, and the gateway takes those pictures back.
    ``continued``: a restart's continuation of the message was lost, and the notice names the message itself."""
    from gateway.session_unattended_unknown import settle_lost_local
    from tests.fixtures.storage_read import transcript_rows
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    store, text = authority.persistence, 'look ' * 200
    with db:
        monkeypatch.setattr(authority, '_schedule', lambda ref: None)
        conn = _connection(authority)
        sent = await _call(conn, 'prompt.submit', text=text, input_id='lost', attachments=[_staged()])
        assert 'error' not in sent, sent
        store.admissions.claim(epoch=authority.epoch, session_id='s')
        seed_messages(store, 's', {'role': 'user', 'content': text})
        original = lost_row = _row(authority, 'lost')
        if continued:
            store.admissions.recover(epoch=(epoch := store.runtime.begin_epoch(instance_id='first restart')))
            store.admissions.resolve_unknown(epoch=epoch, admission_id=original['admission_id'],
                                             generation=original['generation'])
            store.admissions.admit(epoch=epoch, principal_id='human', session_id='s', request_id='restart-resume:lost',
                                   payload={'text': '[a hidden note]', 'display_v1': {'kind': 'hidden'}, 'restart_resume_v1': {
                                       'of': original['admission_id'], 'attempt': 1, 'text': original['payload']['text']}})
            store.admissions.claim(epoch=epoch, session_id='s')
            lost_row = _row(authority, 'restart-resume:lost')
        epoch = store.runtime.begin_epoch(instance_id='next')
        store.admissions.recover(epoch=epoch)
        kept = Path(_row(authority, 'lost')['payload']['attachments_v1']['media'][0]['path'])
        if not picture_left:
            kept.unlink()
        assert settle_lost_local(store, epoch) == 1
        notice = transcript_rows(store, 's')[-1]
        lost = notice['display_metadata']
        assert notice['display_kind'] == 'failed_turn'
        assert (lost['admission_id'], lost['submission_id'], lost['text'].strip()) == (
            original['admission_id'], 'lost', text.strip())
        authority.epoch = epoch
        receipt = await _call(conn, 'prompt.receipt', admission_id=lost_row['admission_id'])
        assert (receipt['result']['status'], receipt['result']['outcome']) == ('terminal', 'interrupted'), receipt
        if not picture_left:
            assert lost['attachments_lost'] is True and 'attachments' not in lost
            return
        assert lost['attachments'] == [{'path': str(kept), 'mime': 'image/png'}]
        for _ in range(2):  # a retry whose answer was lost is sent again under its own id
            again = await _call(conn, 'prompt.submit', text=lost['text'], input_id='again', attachments=lost['attachments'])
            assert 'error' not in again, again
        assert [row[0] for row in _ledger(store)].count('again') == 1
        assert _row(authority, 'again')['payload']['attachments_v1']['media_types'] == ['image/png']


@pytest.mark.asyncio
async def test_a_retained_picture_whose_bytes_changed_is_refused(tmp_path, monkeypatch):
    from gateway.session_ingress_media import admit_attachments
    from persistence.core.errors import AuthorityRefusal
    db, _ = _authority(tmp_path, monkeypatch)
    with db:
        kept = Path(admit_attachments([_staged()])['attachments_v1']['media'][0]['path'])
        kept.chmod(0o600)
        kept.write_bytes(b'not the picture')
        with pytest.raises(AuthorityRefusal, match='invalid_params'):
            admit_attachments([{'path': str(kept), 'mime': 'image/png'}])


@pytest.mark.asyncio
async def test_a_steer_without_an_id_never_joins_the_turn_after_the_one_it_named(tmp_path, monkeypatch):
    """Its turn ended while it waited behind an earlier send: it is a turn of its own, not the next one's."""
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        await _call(conn, 'prompt.submit', text='next', input_id='next', queued=True)
        async with authority.sessions['s'].join_lock:  # an earlier message is still being prepared
            steering = asyncio.create_task(_call(conn, 'session.steer', text='for the first turn',
                                                 execution_generation=generation))
            await _sent_or_waiting(authority, steering)
            turn.release.set()
            turn.release = asyncio.Event()
            await async_wait_until(lambda: authority.executing.get('s') not in (None, generation), what='the next turn')
        reply = await asyncio.wait_for(steering, 10)
        assert reply['result']['disposition'] == 'next_turn', reply
        assert turn.agent.steers == []
        await _finish(authority, turn)
    assert turn.ran == ['running', 'next', 'for the first turn']


@pytest.mark.asyncio
@pytest.mark.parametrize('automated', [False, True])
async def test_a_lost_turn_names_every_message_that_joined_it(tmp_path, monkeypatch, automated):
    """A joined message whose row was saved is never run again, so the notice of the turn that died with it is the
    only way back to it. One picture of two has expired: the other is still offered."""
    from gateway.session_unattended_unknown import settle_lost_local, settle_recovered_unattended
    from tests.fixtures.storage_read import transcript_rows
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    store = authority.persistence
    with db:
        monkeypatch.setattr(authority, '_schedule', lambda ref: None)
        conn = _connection(authority)
        if automated:
            store.admissions.admit(epoch=authority.epoch, principal_id='automation:s', session_id='s', request_id='first',
                                   payload={'text': 'a wake', 'local_automation_v1': {}})
        else:
            await _call(conn, 'prompt.submit', text='first', input_id='first')
        running = store.admissions.claim(epoch=authority.epoch, session_id='s')
        await _call(conn, 'prompt.submit', text='joined', input_id='joined', queued=True,
                    attachments=[_staged('gone.png'), _staged('kept.png')])
        joined = _row(authority, 'joined')
        store.admissions.steer(epoch=authority.epoch, admission_id=joined['admission_id'], generation=running.generation)
        seed_messages(store, 's', {'role': 'user', 'content': 'first'}, {
            'role': 'user', 'content': 'joined', 'display_metadata': {'steer_admissions': [joined['admission_id']]}})
        gone, kept = (Path(media['path']) for media in joined['payload']['attachments_v1']['media'])
        gone.unlink()
        epoch = store.runtime.begin_epoch(instance_id='next')
        store.admissions.recover(epoch=epoch)
        assert _row(authority, 'joined')['outcome'] == 'steered'
        assert settle_recovered_unattended(store, epoch) + settle_lost_local(store, epoch) == 1
        notice = transcript_rows(store, 's')[-1]
    lost = notice['display_metadata']
    assert notice['display_kind'] == 'failed_turn' and 'joined' in notice['content'], notice
    assert lost['text'] == ('joined' if automated else 'first\n\njoined')
    assert lost['submission_id'] == ('joined' if automated else 'first')
    assert lost['attachments'] == [{'path': str(kept), 'mime': 'image/png'}] and lost['attachments_lost'] is True


@pytest.mark.asyncio
async def test_a_retained_picture_replaced_while_it_is_admitted_is_refused(tmp_path, monkeypatch):
    from gateway import session_ingress_media as media
    from persistence.core.errors import AuthorityRefusal
    db, _ = _authority(tmp_path, monkeypatch)
    capture = media.capture_native_media
    with db:
        kept = Path(media.admit_attachments([_staged()])['attachments_v1']['media'][0]['path'])

        def replaced(paths):
            kept.unlink()
            kept.write_bytes(b'not the picture')
            return capture(paths)

        monkeypatch.setattr(media, 'capture_native_media', replaced)
        with pytest.raises(AuthorityRefusal, match='invalid_params'):
            media.admit_attachments([{'path': str(kept), 'mime': 'image/png'}])


def _lose(store, epoch_name):
    """Boot recovery after a hard kill: every lost turn is closed, and the notice of the last one is returned."""
    from gateway.session_unattended_unknown import settle_lost_local, settle_recovered_unattended
    from tests.fixtures.storage_read import transcript_rows
    epoch = store.runtime.begin_epoch(instance_id=epoch_name)
    store.admissions.recover(epoch=epoch)
    assert settle_recovered_unattended(store, epoch) + settle_lost_local(store, epoch) == 1
    return transcript_rows(store, 's')[-1]


@pytest.mark.asyncio
async def test_a_message_that_joined_a_turn_stopped_by_a_restart_is_named_when_its_continuation_is_lost(tmp_path, monkeypatch):
    """A graceful restart settles the joined message ``interrupted``; the hard kill of the continuation loses both."""
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    store = authority.persistence
    with db:
        monkeypatch.setattr(authority, '_schedule', lambda ref: None)
        conn = _connection(authority)
        await _call(conn, 'prompt.submit', text='first', input_id='first')
        running = store.admissions.claim(epoch=authority.epoch, session_id='s')
        await _call(conn, 'prompt.submit', text='joined', input_id='joined', queued=True, attachments=[_staged()])
        joined = _row(authority, 'joined')
        store.admissions.steer(epoch=authority.epoch, admission_id=joined['admission_id'], generation=running.generation)
        store.admissions.settle(epoch=authority.epoch, admission_id=running.admission_id, generation=running.generation,
                                outcome='interrupted', transfers={joined['admission_id']: True})
        assert _row(authority, 'joined')['outcome'] == 'interrupted'
        store.admissions.admit(epoch=authority.epoch, principal_id='human', session_id='s', request_id='restart-resume:first',
                               payload={'text': '[a hidden note]', 'display_v1': {'kind': 'hidden'}, 'restart_resume_v1': {
                                   'of': running.admission_id, 'attempt': 1, 'text': 'first'}})
        store.admissions.claim(epoch=authority.epoch, session_id='s')
        lost = _lose(store, 'next')['display_metadata']
    assert (lost['submission_id'], lost['text'], len(lost['attachments'])) == ('first', 'first\n\njoined', 1)


@pytest.mark.asyncio
@pytest.mark.parametrize('finish_reason, offered', [('stop', False), ('verification_required', True)])
async def test_a_joined_message_is_offered_again_only_without_a_final_answer(tmp_path, monkeypatch, finish_reason, offered):
    """However long the turn was, and not when a stop gate had sent the saved reply back to work."""
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    store = authority.persistence
    with db:
        monkeypatch.setattr(authority, '_schedule', lambda ref: None)
        store.admissions.admit(epoch=authority.epoch, principal_id='automation:s', session_id='s', request_id='wake',
                               payload={'text': 'a wake', 'local_automation_v1': {}})
        running = store.admissions.claim(epoch=authority.epoch, session_id='s')
        await _call(_connection(authority), 'prompt.submit', text='joined', input_id='joined', queued=True)
        joined = _row(authority, 'joined')['admission_id']
        store.admissions.steer(epoch=authority.epoch, admission_id=joined, generation=running.generation)
        seed_messages(store, 's', {'role': 'user', 'content': 'a wake'}, {
            'role': 'user', 'content': 'joined', 'display_metadata': {'steer_admissions': [joined]}},
            *({'role': 'assistant', 'content': f'step {n}'} for n in range(70)),
            {'role': 'assistant', 'content': 'the answer', 'finish_reason': finish_reason})
        notice = _lose(store, 'next')
    assert ((notice['display_metadata'] or {}).get('text') == 'joined') is offered, notice


@pytest.mark.asyncio
@pytest.mark.parametrize('kind', ['agent_message', 'hidden'])
async def test_a_lost_turn_no_person_wrote_is_never_quoted_as_their_message(tmp_path, monkeypatch, kind):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    store = authority.persistence
    with db:
        monkeypatch.setattr(authority, '_schedule', lambda ref: None)
        store.admissions.admit(epoch=authority.epoch, principal_id='human', session_id='s', request_id='not theirs',
                               payload={'text': 'words of an agent', 'display_v1': {'kind': kind}})
        store.admissions.claim(epoch=authority.epoch, session_id='s')
        notice = _lose(store, 'next')
    assert notice['display_kind'] == 'failed_turn'
    assert 'words of an agent' not in notice['content'] and 'your message' not in notice['content'], notice
    assert not notice['display_metadata'], notice


@pytest.mark.asyncio
async def test_every_picture_of_a_lost_turn_can_be_sent_again_together(tmp_path, monkeypatch):
    """Two messages of six and five pictures: more than one message may stage, and none of them is gone."""
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    store = authority.persistence
    with db:
        monkeypatch.setattr(authority, '_schedule', lambda ref: None)
        conn = _connection(authority)
        await _call(conn, 'prompt.submit', text='first', input_id='first', attachments=[_staged(f'a{n}.png') for n in range(6)])
        running = store.admissions.claim(epoch=authority.epoch, session_id='s')
        await _call(conn, 'prompt.submit', text='joined', input_id='joined', queued=True,
                    attachments=[_staged(f'b{n}.png') for n in range(5)])
        joined = _row(authority, 'joined')['admission_id']
        store.admissions.steer(epoch=authority.epoch, admission_id=joined, generation=running.generation)
        seed_messages(store, 's', {'role': 'user', 'content': 'first'}, {
            'role': 'user', 'content': 'joined', 'display_metadata': {'steer_admissions': [joined]}})
        lost = _lose(store, 'next')['display_metadata']
        assert len(lost['attachments']) == 11 and 'attachments_lost' not in lost
        authority.epoch = store.runtime.begin_epoch(instance_id='retry')
        again = await _call(conn, 'prompt.submit', text=lost['text'], input_id='again', attachments=lost['attachments'])
        assert 'error' not in again, again
        refused = await _call(conn, 'prompt.submit', text='x', input_id='x', attachments=[_staged(f'c{n}.png') for n in range(11)])
        assert refused['error']['data']['reason'] == 'invalid_params'


@pytest.mark.asyncio
async def test_a_message_never_passes_an_earlier_one_that_missed_its_turn(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        await _call(conn, 'prompt.submit', text='next', input_id='next', queued=True)
        async with authority.sessions['s'].join_lock:
            steering = asyncio.create_task(_call(conn, 'session.steer', text='earlier', execution_generation=generation))
            await _sent_or_waiting(authority, steering)
            turn.release.set()
            turn.release = asyncio.Event()
            await async_wait_until(lambda: authority.executing.get('s') not in (None, generation), what='the next turn')
        await asyncio.wait_for(steering, 10)
        await _call(conn, 'prompt.submit', text='later', input_id='later')
        assert turn.agent.steers == []
        await _finish(authority, turn)
    # The later one may join the earlier one's own turn, never a turn before it.
    assert turn.ran[:3] == ['running', 'next', 'earlier'], turn.ran


@pytest.mark.asyncio
async def test_an_explicitly_queued_message_does_not_hold_back_the_next_one(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, _ = await _running(authority, monkeypatch)
        conn = _connection(authority)
        await _call(conn, 'prompt.submit', text='for later', input_id='for later', queued=True)
        await _call(conn, 'prompt.submit', text='now', input_id='now')
        assert turn.agent.steers == ['now']
        await _finish(authority, turn)


@pytest.mark.asyncio
@pytest.mark.parametrize('by_steer', [False, True])
async def test_a_later_message_never_passes_one_the_ended_turn_left_unread(tmp_path, monkeypatch, by_steer):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn, buffered = _connection(authority), []
        monkeypatch.setattr(turn.agent, 'withdraw_steer', buffered.__contains__, raising=False)
        monkeypatch.setattr(turn.agent, 'steer', lambda text, images=(), ticket=None, submission_id=None: buffered.append(ticket) or True)
        await _call(conn, 'prompt.submit', text='next', input_id='next', queued=True)
        await _call(conn, 'prompt.submit', text='unread', input_id='unread')
        assert len(buffered) == 1
        turn.release.set()
        turn.release = asyncio.Event()
        await async_wait_until(lambda: authority.executing.get('s') not in (None, generation), what='the next turn')
        back = authority._pending_receipt(_row(authority, 'unread'))
        assert (back.status, bool(back.steering), back.execution_generation) == ('queued', False, None)
        if by_steer:  # the TUI's steer carries no id
            await _call(conn, 'session.steer', text='later', execution_generation=authority.executing['s'])
        else:
            await _call(conn, 'prompt.submit', text='later', input_id='later')
        assert len(buffered) == 1, 'it joined the turn ahead of the unread one'
        await _finish(authority, turn)
    assert turn.ran[:3] == ['running', 'next', 'unread'], turn.ran


@pytest.mark.asyncio
async def test_a_turn_never_takes_more_pictures_than_one_request_may_hold(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, conn = Turn(monkeypatch), _connection(authority)
        for name, count in (('first', 10), ('second', 10), ('third', 1)):
            await _call(conn, 'prompt.submit', text=name, input_id=name, attachments=[_staged(f'{name}{n}.png') for n in range(count)])
            await asyncio.wait_for(turn.claimed.wait(), 30)
        assert turn.agent.steers == ['second'] and _row(authority, 'third')['status'] == 'queued'
        await _finish(authority, turn)
    assert turn.ran == ['first', 'third']


@pytest.mark.asyncio
async def test_a_message_sent_before_the_agent_exists_waits_behind_one_the_turn_has_no_room_for(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, conn = Turn(monkeypatch), _connection(authority)
        await _call(conn, 'prompt.submit', text='first', input_id='first', attachments=[_staged(f'f{n}.png') for n in range(10)])
        await asyncio.wait_for(turn.claimed.wait(), 30)
        await _call(conn, 'prompt.submit', text='second', input_id='second', attachments=[_staged(f's{n}.png') for n in range(10)])
        agent = authority.adopted.pop('s')  # the turn is building its agent again
        await _call(conn, 'prompt.submit', text='no room', input_id='no room', attachments=[_staged('n.png')])
        await _call(conn, 'prompt.submit', text='later', input_id='later')
        authority.adopted['s'] = agent
        await async_wait_until(lambda: not authority.__dict__['steers_awaiting_agent'], what='the waiting ones are decided')
        assert turn.agent.steers == ['second']
        await _finish(authority, turn)
    assert turn.ran == ['first', 'no room', 'later']


@pytest.mark.asyncio
async def test_two_picture_messages_handed_over_at_once_never_share_the_last_room(tmp_path, monkeypatch):
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    with db:
        turn, conn = Turn(monkeypatch), _connection(authority)
        await _call(conn, 'prompt.submit', text='first', input_id='first', attachments=[_staged(f'f{n}.png') for n in range(10)])
        await asyncio.wait_for(turn.claimed.wait(), 30)
        for name in ('a', 'b'):
            await _call(conn, 'prompt.submit', text=name, input_id=name, queued=True,
                        attachments=[_staged(f'{name}{n}.png') for n in range(6)])
        await asyncio.gather(*(_call(conn, 'prompt.steer_queued', admission_id=_row(authority, name)['admission_id'])
                               for name in ('a', 'b')))
        assert len(turn.agent.steers) == 1, turn.agent.steers
        await _finish(authority, turn)


@pytest.mark.asyncio
async def test_only_pictures_count_against_the_room_for_pictures():
    from types import SimpleNamespace
    from unittest.mock import patch
    from gateway import session_queued_controls as controls
    kinds = ['image/png'] * 15 + ['audio/ogg']
    row = {'generation': 1, 'status': 'started', 'payload': {'attachments_v1': {
        'media': [{'path': f'/{n}'} for n in range(16)], 'media_types': kinds}}}
    with patch.object(controls, 'pending_rows', lambda *_: [row]):
        await controls._room_for(SimpleNamespace(), None, 1, ('p',) * 5)
        with pytest.raises(controls.AuthorityRefusal):
            await controls._room_for(SimpleNamespace(), None, 1, ('p',) * 6)


@pytest.mark.asyncio
@pytest.mark.parametrize('by_steer', [False, True])
async def test_a_later_message_never_passes_one_still_waiting_for_the_ended_turns_agent(tmp_path, monkeypatch, by_steer):
    """The next turn starts before the waiting message's poll sees that its own turn is over."""
    from gateway import session_queued_controls as controls
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    polled = asyncio.Event()

    class Held:
        sleep = staticmethod(lambda _: polled.wait())

        def __getattr__(self, name):
            return getattr(asyncio, name)

    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        await _call(conn, 'prompt.submit', text='next', input_id='next', queued=True)
        authority.adopted.pop('s')  # the turn is still building its agent
        monkeypatch.setattr(controls, 'asyncio', Held())
        await _call(conn, 'prompt.submit', text='earlier', input_id='earlier')
        turn.release.set()
        turn.release = asyncio.Event()
        await async_wait_until(lambda: authority.adopted.get('s', (None, None))[0] not in (None, generation), what='the next turn')
        if by_steer:
            await _call(conn, 'session.steer', text='later', execution_generation=authority.executing['s'])
        else:
            await _call(conn, 'prompt.submit', text='later', input_id='later')
        assert turn.agent.steers == [], 'it joined the turn ahead of the earlier one'
        polled.set()
        await async_wait_until(lambda: not authority.__dict__['steers_awaiting_agent'], what='the waiting one is decided')
        await _finish(authority, turn)
    assert turn.ran[:3] == ['running', 'next', 'earlier'], turn.ran


@pytest.mark.asyncio
async def test_an_ended_turns_late_poll_does_not_keep_a_message_from_the_turn_now_running(tmp_path, monkeypatch):
    from gateway import session_queued_controls as controls
    db, authority = _authority(tmp_path, monkeypatch)
    interactive(authority.persistence)
    polls = []

    class Held:
        @staticmethod
        async def sleep(_):
            polls.append(asyncio.Event())
            await polls[-1].wait()

        def __getattr__(self, name):
            return getattr(asyncio, name)

    with db:
        turn, generation = await _running(authority, monkeypatch)
        conn = _connection(authority)
        authority.adopted.pop('s')
        monkeypatch.setattr(controls, 'asyncio', Held())
        await _call(conn, 'prompt.submit', text='earlier', input_id='earlier')
        await async_wait_until(lambda: len(polls) == 1, what='it waits for the first turn')
        turn.release.set()
        turn.release = asyncio.Event()
        await async_wait_until(lambda: authority.adopted.get('s', (None, None))[0] not in (None, generation), what='its own turn')
        agent = authority.adopted.pop('s')  # which is building its agent too
        await _call(conn, 'prompt.submit', text='later', input_id='later')
        await async_wait_until(lambda: len(polls) == 2, what='the later one waits for this turn')
        polls[0].set()
        await async_wait_until(lambda: ('s', generation) not in authority.__dict__['steers_awaiting_agent'], what='the late poll')
        authority.adopted['s'] = agent
        polls[1].set()
        await async_wait_until(lambda: not authority.__dict__['steers_awaiting_agent'], what='the later one is decided')
        assert turn.agent.steers == ['later']
        await _finish(authority, turn)
    assert turn.ran == ['running', 'earlier']
