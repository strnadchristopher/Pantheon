"""G4: why sends failed, one regression per real cause found on the canonical socket."""
import pytest

from gateway.drain_control import RESTART_WAIT_REASON
from tests.gateway.test_active_chats import chat, second_client
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import synthetic_owner  # autouse owner fixture

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def submit(viewer, sid, input_id, text='Run the checks'):
    return viewer.dispatch({'id': 1, 'method': 'prompt.submit',
                            'params': {'session_id': sid, 'input_id': input_id, 'text': text}})


@pytest.mark.asyncio
async def test_a_reconnected_socket_can_send_before_it_resumes(tmp_path, monkeypatch):
    """The phone wakes, its new socket sends at once: it was refused ``resume required`` (a failed send)."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        phone, _ = second_client(env)
        try:
            sid = chat(env, 'woken', {'role': 'user', 'content': 'Earlier'})
            reply = await submit(phone, sid, 'after-wake')
            assert 'result' in reply, reply
            assert [row.request_id for row in env.store.admissions.list(session_id=sid)] == ['after-wake']
        finally:
            await phone.close()


@pytest.mark.asyncio
async def test_a_retried_send_on_a_new_socket_is_the_same_admission(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = chat(env, 'retried', {'role': 'user', 'content': 'Earlier'})
        first, _ = second_client(env)
        reply = await submit(first, sid, 'same-key')
        await first.close()  # the socket dropped before the ack arrived
        second, _ = second_client(env)
        try:
            again = await submit(second, sid, 'same-key')
            assert again['result']['admission_id'] == reply['result']['admission_id']
            assert len(env.store.admissions.list(session_id=sid)) == 1
        finally:
            await second.close()


@pytest.mark.asyncio
async def test_a_send_during_a_restart_wait_is_queued_not_refused(tmp_path, monkeypatch):
    """Only the local operator socket queued during a restart's after-turn wait; a phone or a remote
    desktop got ``runtime_draining`` and the message was lost unless the person typed it again."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        phone, _ = second_client(env)
        try:
            sid = chat(env, 'restart', {'role': 'user', 'content': 'Earlier'})
            await phone.dispatch({'id': 1, 'method': 'session.resume', 'params': {'session_id': sid}})
            monkeypatch.setattr(env.runner, '_draining', True, raising=False)
            monkeypatch.setattr(env.runner, '_running', True, raising=False)
            monkeypatch.setattr(env.runner, 'session_runtime_descriptor', {'drain_reason': RESTART_WAIT_REASON},
                                raising=False)
            reply = await submit(phone, sid, 'during-restart')
            assert 'result' in reply, reply
            assert reply['result']['status'] == 'queued'
        finally:
            await phone.close()
