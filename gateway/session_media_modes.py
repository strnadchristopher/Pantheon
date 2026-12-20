"""``media.input_modes``: whether this chat's model takes attached audio and video natively (G7).

A client asks before sending, so it can say "This model can't listen to audio; it will get the file path"
instead of the person finding out from the reply. The verdict is the one the turn itself uses
(``GatewayInboundNativeMediaMixin._decide_media_input_modes``: ``agent.audio_input_mode`` /
``agent.video_input_mode`` and the model's catalog), for the route the chat's next turn runs on.

``video_read``: on api.openai.com GPT-6.3 Astra reads the video file itself (``agent/transports/video_read.py``);
every other route gets uniformly sampled frames plus the soundtrack, the one video shape those routes take.
"""
from __future__ import annotations

import asyncio
import logging
from functools import partial

from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)


def _modes(authority, session_id):
    live = authority.sessions.get(session_id)
    runner = authority.runner
    source = getattr(live, 'source', None)
    route = getattr(live, 'route', None)
    audio, video = runner._decide_media_input_modes(source=source, session_key=route)
    video_read, model, provider = False, None, None
    try:
        from agent.transports.codex import _is_openai_api_origin
        from agent.transports.video_read import model_reads_video
        from hermes_cli.config import load_config
        turn_model, runtime = runner._resolve_session_agent_runtime(source=source, session_key=route,
                                                                   user_config=load_config())
        runtime = runtime if isinstance(runtime, dict) else {}
        model, provider = (turn_model or None), (runtime.get('provider') or None)
        # agent/transports/codex.py's own rule: the OpenAI API (never the ChatGPT Codex backend) and Astra.
        video_read = (video == 'native' and _is_openai_api_origin(runtime.get('base_url'))
                      and model_reads_video(turn_model))
    except Exception:  # the audio/video verdicts stand without the model/route detail
        logger.debug('media.input_modes: no route detail for session %s', session_id, exc_info=True)
    return {'audio': audio, 'video': video, 'video_read': bool(video_read), 'model': model, 'provider': provider}


async def input_modes(connection, ref, params):
    if set(params) - {'session_id', 'profile'} or not isinstance(params.get('session_id'), str):
        raise AuthorityRefusal('invalid_params', field='session_id')
    connection.authority.authorize(connection.actor, ref, 'session:read')
    return await asyncio.to_thread(_modes, connection.authority, params['session_id'])


def handlers(connection):
    return {'media.input_modes': partial(input_modes, connection)}
