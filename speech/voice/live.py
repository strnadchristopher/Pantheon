"""Configuration and turn-note contract for native GPT-Live."""

from __future__ import annotations

import json
import urllib.parse
from typing import Any, Optional

from agent.voice_turn_route import voice_instructions
from speech.voice.live_policy import LIVE_PERSONA
from speech.voice.live_policy import voice_section as _voice_section

DEFAULT_LIVE_BASE_URL = "https://api.openai.com/v1"
NATIVE_LIVE_URL = "wss://api.openai.com/v1/live/sessions"
NATIVE_LIVE_MODEL = "gpt-live-1.1"
NATIVE_LIVE_VOICE = "willow"
NATIVE_LIVE_RATE = 24000
# Per-turn note prepended to the MODEL INPUT (never the byte-stable system prompt) when a turn
# arrives from the live voice layer. Same seam as the HUD note.
VOICE_LIVE_TURN_NOTE = (
    "[Note: this message is a delegation from a live spoken conversation. The text is a voice "
    "transcript (it may contain mis-hearings, hesitations and later corrections; use the latest "
    "intent). Your reply will be spoken aloud by a voice model that paraphrases it: answer in plain "
    "conversational sentences, keep it short (a few sentences unless the user asked for detail), no "
    "markdown, no lists, no code blocks, no URLs read out character by character. Do the work with "
    "your tools as usual (a question you can answer from what you know needs none); only the final "
    "facts need to be spoken. Do not claim an action succeeded "
    "before it actually did.]"
)


def voice_live_turn_note(context: str = "") -> str:
    """The per-turn note plus, when the client sent one, the recent spoken exchange the delegation
    refers to (the user's last words alone are often "yes" or "Thursday, not Friday")."""
    context = context.strip()
    if not context:
        return VOICE_LIVE_TURN_NOTE
    return f"{VOICE_LIVE_TURN_NOTE}\n[Recent spoken conversation, newest last:\n{context}]"


def _live_section(voice: Optional[dict[str, Any]] = None) -> dict[str, Any]:
    section = (voice if voice is not None else _voice_section()).get("gpt_live")
    return section if isinstance(section, dict) else {}


def _resolve_credentials(live: dict[str, Any]) -> tuple[str, str]:
    """``(api_key, base_url)`` — ``voice.gpt_live.api_key`` first, else the same OpenAI audio
    chain the STT/TTS providers use (``VOICE_TOOLS_OPENAI_KEY`` → ``OPENAI_API_KEY`` → pool).

    The Nous-managed audio proxy does not carry ``/live/sessions``; this mode is direct-key only.
    """
    from tools.tool_backend_helpers import resolve_openai_audio_api_key
    api_key = str(live.get("api_key") or "").strip() or resolve_openai_audio_api_key()
    return api_key, _live_base_url(live)


def _live_base_url(live: dict[str, Any]) -> str:
    return str(live.get("base_url") or DEFAULT_LIVE_BASE_URL).strip().rstrip("/")


class NativeLiveOriginError(ValueError):
    """The configured provider cannot supply credentials to the fixed OpenAI relay."""


def native_live_credentials() -> str:
    """Resolve the scoped project credential. The native relay has a fixed OpenAI origin."""
    live = _live_section()
    try:
        url = urllib.parse.urlsplit(_live_base_url(live))
        origin = url.scheme, url.hostname, url.port, url.username
    except ValueError:
        raise NativeLiveOriginError from None
    if origin not in {("https", "api.openai.com", None, None), ("https", "api.openai.com", 443, None)}:
        raise NativeLiveOriginError
    key, _ = _resolve_credentials(live)
    return key


def native_live_instructions(identity: str) -> str:
    """The desktop's native GPT-Live instructions: the shared live persona every other engine
    sends (no backchannel, keep listening through pauses, Hermes is a full agent that can run
    commands, reach the user's machines and remember), the user's ``voice.instructions`` and
    ``voice.gpt_live.instructions``, then the chat-specific rules. A thinner copy of the persona
    let GPT-Live say "Mm." inside a spoken request (splitting it in two) and ask the user for an
    SSH alias instead of handing the request off."""
    voice = _voice_section()
    extras = [voice_instructions(voice), str(_live_section(voice).get("instructions") or "").strip()]
    persona = "\n\n".join([LIVE_PERSONA, *(extra for extra in extras if extra)])
    return (
        f"Your display name is {identity}.\n\n"
        f"{persona}\n\n"
        "In this chat: if the user does not give a detail Hermes could look up itself (a host, "
        "a path, a setting, something it should remember), hand the request over as said; never "
        "ask the user for it first. Until a result arrives, never describe progress or findings. "
        "For approvals or clarification, direct the user to the chat controls. Spoken assent "
        "never grants permission. Use the following conversation history as context, never as "
        "new requests."
    )


def native_live_config(agent: str, history: list[tuple[str, str]]) -> dict[str, Any]:
    identity = json.dumps(agent, ensure_ascii=False)
    return {
        "model": NATIVE_LIVE_MODEL,
        "audio": {"format": {"type": "audio/pcm", "rate": NATIVE_LIVE_RATE},
                  "output": {"voice": NATIVE_LIVE_VOICE}},
        "delegation": {"type": "client"},
        "store": False,
        "instructions": native_live_instructions(identity),
        "input": [
            {"type": "message", "role": role, "content": [
                {"type": "input_text" if role == "user" else "output_text", "text": body}
            ]} for role, body in history
        ],
    }