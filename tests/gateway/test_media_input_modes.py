"""G7: a clip the desktop or phone attaches reaches the model as audio/video when it takes them, and the
client can tell before sending."""
import asyncio
from types import SimpleNamespace

import pytest

from gateway import session_ingress_media as ingress
from gateway.platforms.base import MessageEvent, MessageType
from gateway.run_inbound import GatewayInboundMixin
from gateway.run_inbound_native_media import GatewayInboundNativeMediaMixin, consume_native_media
from tests.gateway.test_active_chats import chat
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import synthetic_owner  # autouse owner fixture

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def _restored_event(tmp_path, monkeypatch):
    """What the owner rebuilds from a desktop/phone prompt.submit carrying two staged clips."""
    beeps, clip = tmp_path / 'clip-beeps.wav', tmp_path / 'clip-walk.mp4'
    beeps.write_bytes(b'RIFF')
    clip.write_bytes(b'mp4')
    payload = {'attachments_v1': {'media': [{'path': str(beeps)}, {'path': str(clip)}],
                                  'media_types': ['audio/wav', 'video/mp4']}}
    monkeypatch.setattr(ingress, 'restore_native_media', lambda media: [item['path'] for item in media])
    restored = ingress.restore_attachments(payload)
    event = MessageEvent(text='What is in these?', message_type=restored['message_type'],
                         media_urls=restored['media_urls'], media_types=restored['media_types'], source=SimpleNamespace())
    return event, beeps, clip


def _runner(modes):
    state = SimpleNamespace(persistent=SimpleNamespace(native_media={}))
    runner = SimpleNamespace(_decide_media_input_modes=lambda **_: modes, _session_state=lambda key: state,
                             _peek_session_state=lambda key: state)
    runner._route_inbound_native_media = GatewayInboundNativeMediaMixin._route_inbound_native_media.__get__(runner)
    return runner


def test_clips_from_a_client_reach_a_model_that_takes_them_natively_never_through_stt(tmp_path, monkeypatch):
    event, beeps, clip = _restored_event(tmp_path, monkeypatch)
    images, stt, audio, video = GatewayInboundMixin._classify_inbound_media(event, False)
    assert (images, stt, audio, video) == ([], [], [str(beeps)], [str(clip)])  # a file, never a voice note
    runner = _runner(('native', 'native'))
    left = asyncio.run(runner._route_inbound_native_media(event.source, 'k', audio, video))
    assert left == ([], [])  # no path note: both ride the turn natively
    media = consume_native_media(runner, 'k')
    assert media['audio'] == [str(beeps)] and media['video'] == [str(clip)] and media['video_audio'] is True
    assert consume_native_media(runner, 'k') == {}  # taken once


def test_a_model_that_cannot_take_them_gets_the_file_paths_instead(tmp_path, monkeypatch):
    event, beeps, clip = _restored_event(tmp_path, monkeypatch)
    _, _, audio, video = GatewayInboundMixin._classify_inbound_media(event, False)
    runner = _runner(('text', 'text'))
    assert asyncio.run(runner._route_inbound_native_media(event.source, 'k', audio, video)) == (
        [str(beeps)], [str(clip)])
    assert consume_native_media(runner, 'k') == {}


@pytest.mark.asyncio
@pytest.mark.parametrize('modes', [('native', 'native'), ('native', 'text'), ('text', 'text')])
async def test_a_client_learns_the_modes_before_sending(tmp_path, monkeypatch, modes):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = chat(env, 'clips')
        await rpc(env.viewer, 'session.resume', session_id=sid)
        monkeypatch.setattr(env.runner, '_decide_media_input_modes', lambda **_: modes, raising=False)
        found = await rpc(env.viewer, 'media.input_modes', session_id=sid)
        assert (found['audio'], found['video']) == modes and found['video_read'] is False


@pytest.mark.asyncio
@pytest.mark.parametrize('base_url, model, expected', [
    ('https://api.openai.com/v1', 'gpt-6.3-astra', True),
    ('https://chatgpt.com/backend-api/codex', 'gpt-6.3-astra', False),
    ('https://api.openai.com/v1', 'gpt-6.2-sol', False),
])
async def test_video_read_is_offered_only_where_the_transport_sends_it(tmp_path, monkeypatch, base_url, model, expected):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = chat(env, 'astra')
        await rpc(env.viewer, 'session.resume', session_id=sid)
        monkeypatch.setattr(env.runner, '_decide_media_input_modes', lambda **_: ('native', 'native'), raising=False)
        monkeypatch.setattr(env.runner, '_resolve_session_agent_runtime', lambda **_: (
            model, {'provider': 'openai', 'base_url': base_url}), raising=False)
        found = await rpc(env.viewer, 'media.input_modes', session_id=sid)
        assert found['video_read'] is expected and found['model'] == model
