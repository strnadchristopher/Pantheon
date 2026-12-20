"""Which live voice engine a call uses when the client names none (G6).

One click on the live voice button starts a call; nobody is asked for a provider. The order tried:

1. the engine Settings → Voice pins (``voice.voice_chat_mode`` naming a native live engine),
2. the engine the last successful call used (remembered per profile),
3. the rest in :data:`ORDER`.

``native_voice`` walks that list and falls through to the next engine when one cannot start (no
credential, a refused key, the plan's allowance spent, the vendor down); the first that starts is
remembered. ``voice.live_default`` tells a client which engine a click will try first.
"""
from __future__ import annotations

import asyncio
import json
import logging
from functools import partial
from pathlib import Path

from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)

ORDER = ('chatgpt-live', 'gpt-live', 'grok-live', 'gemini-live', 'elevenlabs-live', 'nous-live')
LABELS = {'chatgpt-live': 'ChatGPT', 'gpt-live': 'GPT-Live', 'grok-live': 'Grok', 'gemini-live': 'Gemini',
          'elevenlabs-live': 'ElevenLabs', 'nous-live': 'Nous credits'}
_FILE = 'voice_live_last.json'


def _state(home) -> Path:
    return Path(home) / _FILE


def last_used(home) -> str | None:
    try:
        engine = json.loads(_state(home).read_text(encoding='utf-8')).get('engine')
    except (OSError, ValueError, AttributeError):
        return None
    return engine if engine in ORDER else None


def remember(home, engine) -> None:
    if engine not in ORDER or home is None:
        return
    try:
        path = _state(home)
        tmp = path.with_suffix('.tmp')
        tmp.write_text(json.dumps({'engine': engine}), encoding='utf-8')
        tmp.replace(path)
    except OSError:
        logger.debug('voice: could not remember %s', engine, exc_info=True)


def pinned(home) -> str | None:
    """The engine Settings → Voice pins for live calls, if it names one."""
    try:
        from hermes_cli.config import load_config
        from speech.voice.live_engines import normalize_voice_chat_mode
        from tui_gateway.native_voice import profile_config_scope
        with profile_config_scope(Path(home)):
            voice = load_config().get('voice') or {}
        mode = normalize_voice_chat_mode(voice.get('voice_chat_mode')) if isinstance(voice, dict) else None
    except Exception:  # health: allow BLE001 -- an unreadable config pins nothing
        return None
    return mode if mode in ORDER else None


def candidates(home) -> list[str]:
    """Engines to try, in order, for a call that named none."""
    ordered = [engine for engine in (pinned(home), last_used(home)) if engine]
    return list(dict.fromkeys([*ordered, *ORDER]))


def describe(home) -> dict:
    """``voice.live_default``: the engine a click tries first, and why."""
    first = pinned(home)
    source = 'settings' if first else None
    if first is None and (first := last_used(home)):
        source = 'last_used'
    if first is None:
        first, source = ORDER[0], 'default'
    return {'engine': first, 'label': LABELS[first], 'source': source, 'fallbacks': candidates(home)}


async def live_default_rpc(connection, ref, params):
    """``voice.live_default``: the engine one click on live voice tries first, and the fallbacks."""
    if set(params) - {'profile'}:
        raise AuthorityRefusal('invalid_params')
    if 'session:read' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    return await asyncio.to_thread(describe, connection.actor.profile_id)


def handlers(connection):
    return {'voice.live_default': partial(live_default_rpc, connection)}
