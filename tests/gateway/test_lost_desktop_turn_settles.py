"""A Desktop message whose turn was lost in a hard restart, with a side-effecting call unanswered, never runs
again: the chat says which message was lost, and what was queued behind it runs."""
import pytest

from tests.gateway.test_prompt_queued_controls import interactive


@pytest.mark.asyncio
@pytest.mark.parametrize('source, settles', [('gui', True), ('local', True), ('api_server', False)])
async def test_a_lost_desktop_turn_closes_with_its_message_quoted_and_the_queue_continues(
        tmp_path, monkeypatch, source, settles):
    from gateway.config import GatewayConfig
    from gateway.run import GatewayRunner
    from gateway.session_authority import SessionAuthority, initialize_session_authority
    from persistence.conversation.messages import TranscriptRead
    from persistence.conversation.sessions import NewSession

    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    monkeypatch.setattr('gateway.run._hermes_home', tmp_path)
    monkeypatch.setattr('gateway.session_restart_resume.unanswered_effects', lambda store, sid: ('terminal',))
    monkeypatch.setattr(SessionAuthority, '_schedule', lambda self, ref: None)
    runner = GatewayRunner(GatewayConfig(multiplex_profiles=False, sessions_dir=tmp_path / 'sessions'))
    try:
        dead = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id='dead')
        store = dead.persistence
        store.sessions.create(NewSession(session_id='s', source=source))
        interactive(store, source=source)
        for name in ('book the flight', 'and a hotel'):
            store.admissions.admit(epoch=dead.epoch, principal_id='human', session_id='s', request_id=name,
                                   payload={'text': name})
        store.admissions.claim(epoch=dead.epoch, session_id='s')  # running when the process died

        booted = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id='booted')
        rows = {row.request_id: (row.status, row.outcome)
                for row in booted.persistence.admissions.list(session_id='s', pending_only=False)}
        said = [row.content for row in booted.persistence.messages.read_transcript('s', TranscriptRead())
                if row.display_kind == 'failed_turn']
        assert rows['and a hotel'] == ('queued', None)
        if settles:
            assert rows['book the flight'] == ('terminal', 'interrupted')
            assert len(said) == 1 and '"book the flight"' in said[0] and 'not be run again' in said[0], said
            assert booted.persistence.admissions.claim(epoch=booted.epoch, session_id='s').request_id == 'and a hotel'
        else:  # an API caller resolves its own lost run
            assert rows['book the flight'][0] == 'unknown' and not said
    finally:
        runner.session_store.close_all_db_handles()


@pytest.mark.asyncio
async def test_a_lost_turn_whose_transcript_cannot_be_read_closes_and_the_gateway_still_starts(tmp_path, monkeypatch):
    from gateway.config import GatewayConfig
    from gateway.run import GatewayRunner
    from gateway.session_authority import SessionAuthority, initialize_session_authority
    from persistence.conversation.sessions import NewSession
    from persistence.core.errors import CorruptStoreError

    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    monkeypatch.setattr('gateway.run._hermes_home', tmp_path)
    monkeypatch.setattr(SessionAuthority, '_schedule', lambda self, ref: None)
    runner = GatewayRunner(GatewayConfig(multiplex_profiles=False, sessions_dir=tmp_path / 'sessions'))
    try:
        dead = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id='dead')
        store = dead.persistence
        store.sessions.create(NewSession(session_id='s', source='gui'))
        interactive(store, source='gui')
        for name in ('book the flight', 'and a hotel'):
            store.admissions.admit(epoch=dead.epoch, principal_id='human', session_id='s', request_id=name,
                                   payload={'text': name})
        store.admissions.claim(epoch=dead.epoch, session_id='s')

        def unreadable(self, *args, **kwargs):
            raise CorruptStoreError('database disk image is malformed')
        with monkeypatch.context() as broken:
            broken.setattr(type(store.messages), 'read_transcript', unreadable)
            booted = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id='booted')
        rows = {row.request_id: row for row in booted.persistence.admissions.list(session_id='s', pending_only=False)}
        assert (rows['book the flight'].status, rows['book the flight'].outcome) == ('terminal', 'interrupted')
        assert rows['and a hotel'].status == 'queued'
        from persistence.conversation.messages import TranscriptRead
        said = [row.content for row in booted.persistence.messages.read_transcript('s', TranscriptRead())
                if row.display_kind == 'failed_turn']
        assert len(said) == 1 and '"book the flight"' in said[0], said
    finally:
        runner.session_store.close_all_db_handles()
