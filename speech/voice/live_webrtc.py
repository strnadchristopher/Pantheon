"""Browser GPT-Live WebRTC and subscription-only ChatGPT WebRTC negotiation.

The Codex subscription call was first mapped for Hermes by dr3007 in #166296.
"""

from __future__ import annotations

import json
import re
import urllib.error
import urllib.parse
import urllib.request
import uuid
from dataclasses import replace
from typing import Any, Optional

from agent.codex_headers import codex_cloudflare_headers
from agent.voice_turn_route import voice_instructions
from hermes_cli import auth_codex
from hermes_cli.auth_constants import AuthError, CODEX_RATE_LIMITED_CODE, DEFAULT_CODEX_BASE_URL, httpx
from hermes_cli.urllib_security import open_credentialed_url
from speech.voice import live_auth, live_nous
from speech.voice.live_auth import LiveCredential
from speech.voice.live_policy import LIVE_PERSONA, MissingLiveCredential, voice_section
from tools import tool_backend_helpers

DEFAULT_LIVE_MODEL = "gpt-live-1.1"
DEFAULT_LIVE_VOICE = "marin"
DEFAULT_LIVE_BASE_URL = "https://api.openai.com/v1"


def _live_section(voice: Optional[dict[str, Any]] = None) -> dict[str, Any]:
    section = (voice if voice is not None else voice_section()).get("gpt_live")
    return section if isinstance(section, dict) else {}


# The ChatGPT sign-in's live model and voices (Codex's voice catalog; the API voices above are refused).
# The model is the one openai/codex sends (codex-rs/core/src/realtime_conversation.rs
# DEFAULT_FRAMELESS_REALTIME_MODEL); Codex sends the same id on every plan.
CHATGPT_LIVE_MODEL = "gpt-live-1.1-codex"
CHATGPT_LIVE_VOICES = ("sol", "arbor", "breeze", "cove", "ember", "juniper", "maple", "spruce", "vale")
_CHATGPT_CALL_QUERY = "intent=quicksilver&architecture=avas"
# The data-channel dialect this call speaks: openai/codex's frameless bidi protocol
# (``input_transcript.added``, ``delegation.created``, ``session.context.append``…), not the Live
# API's ``session.*`` events, which it rejects. The native socket translates at the wire
# (speech/voice/native_rtc.py); the API key's ``/live/sessions`` keeps the Live API events.
CHATGPT_WIRE_PROTOCOL = "frameless_bidi"
_SDP_LIMIT = 256 * 1024

SOURCE_CONFIG = "voice.gpt_live.api_key"
SOURCE_API_KEY = "OpenAI API key"
SOURCE_CHATGPT = "ChatGPT subscription"
NO_CREDENTIAL_REASON = ("Sign in with ChatGPT, add an OpenAI API key, or sign in to a paid Nous account "
                        "(hermes auth add openai-codex, OPENAI_API_KEY or voice.gpt_live.api_key, "
                        "hermes auth add nous)")
NO_NOUS_REASON = "GPT-Live on Nous needs a Nous account with paid access (hermes auth add nous)"
ACCESS = live_auth.EngineAccess(engine="GPT-Live", account="ChatGPT", vendor="OpenAI",
                                config_key="voice.gpt_live.auth", sign_in="hermes auth add openai-codex",
                                nous=True)


def _chatgpt_sign_in(read_only: bool) -> Optional[LiveCredential]:
    """The profile's ``openai-codex`` sign-in (bearer + Codex base URL), or None."""
    owned = live_auth.scoped_sign_in_tokens("openai-codex")
    if owned == set():
        return None
    try:
        # Start with the stored grant. This keeps missing or invalid profile logins from
        # triggering the general resolver's external-login adoption.
        creds = auth_codex.resolve_codex_runtime_credentials(read_only=True)
        access_token = str(creds.get("api_key") or "").strip()
        if owned is not None and access_token not in owned:
            return None
        if not read_only and auth_codex._codex_access_token_is_expiring(
            access_token, auth_codex.CODEX_ACCESS_TOKEN_REFRESH_SKEW_SECONDS,
        ):
            creds = auth_codex.resolve_codex_runtime_credentials()
    except AuthError as exc:
        if exc.code == CODEX_RATE_LIMITED_CODE:
            raise live_auth.LiveAllowance("ChatGPT voice allowance is exhausted.") from None
        return None
    except (httpx.HTTPError, OSError):
        return None
    token = str(creds.get("api_key") or "").strip()
    base = str(creds.get("base_url") or "").strip().rstrip("/")
    if creds.get("provider") != "openai-codex" or not token or not base:
        return None
    if owned is not None and token not in owned:
        if read_only or token not in (live_auth.scoped_sign_in_tokens("openai-codex") or ()):
            return None
    return LiveCredential(token, base, live_auth.KIND_SUBSCRIPTION, SOURCE_CHATGPT)


def _api_key(live: dict[str, Any]) -> Optional[LiveCredential]:
    """``voice.gpt_live.api_key``, else the OpenAI audio chain the STT/TTS providers use
    (``VOICE_TOOLS_OPENAI_KEY`` → ``OPENAI_API_KEY`` → pool). The Nous-managed audio proxy does
    not carry ``/live/sessions``."""
    base_url = str(live.get("base_url") or DEFAULT_LIVE_BASE_URL).strip().rstrip("/")
    explicit = str(live.get("api_key") or "").strip()
    if explicit:
        return LiveCredential(explicit, base_url, live_auth.KIND_API_KEY, SOURCE_CONFIG, SOURCE_CONFIG)
    key, env_var = tool_backend_helpers.resolve_openai_audio_api_key_source()
    return LiveCredential(key, base_url, live_auth.KIND_API_KEY, SOURCE_API_KEY, env_var) if key else None


def _browser_preference(live: dict[str, Any]) -> str:
    # The pre-probe browser route uses an API key. Subscription is an explicit selection.
    return live_auth.auth_preference(live) if live.get("auth") else live_auth.AUTH_API_KEY


def _status_sign_in() -> LiveCredential | None:
    try:
        return _chatgpt_sign_in(True)
    except live_auth.LiveAllowance:
        return None


def _chatgpt_voice(live: dict[str, Any]) -> str:
    """The configured voice when the ChatGPT catalog has it, else ``""`` (the vendor default)."""
    voice = str(live.get("voice") or "").strip().lower()
    return voice if voice in CHATGPT_LIVE_VOICES else ""


def live_instructions(live: Optional[dict[str, Any]] = None, voice: Optional[dict[str, Any]] = None) -> str:
    """The live persona plus the user's ``voice.instructions`` (every voice conversation) and
    ``voice.gpt_live.instructions`` (this mode only)."""
    voice = voice if voice is not None else voice_section()
    live = live if live is not None else _live_section(voice)
    extras = [voice_instructions(voice), str(live.get("instructions") or "").strip()]
    return "\n\n".join([LIVE_PERSONA, *(extra for extra in extras if extra)])


def gpt_live_status(voice: dict[str, Any]) -> dict[str, Any]:
    """Non-secret readiness of the GPT-Live engine for this profile. Never returns the key."""
    live = _live_section(voice)
    preference = _browser_preference(live)
    sign_in, key = _status_sign_in(), _api_key(live)
    subscription = preference == live_auth.AUTH_SUBSCRIPTION or (
        preference == live_auth.AUTH_AUTO and sign_in is not None
    )
    return {
        # The browser route has no Nous credits (the native client runs them as ``nous-live``).
        **live_auth.access_status(replace(ACCESS, nous=False), preference, sign_in, key, NO_CREDENTIAL_REASON),
        "model": CHATGPT_LIVE_MODEL if subscription else str(live.get("model") or DEFAULT_LIVE_MODEL),
        "voice": _chatgpt_voice(live) if subscription else str(live.get("voice") or DEFAULT_LIVE_VOICE),
    }


def _native_preference(live: dict[str, Any]) -> str:
    """``voice.gpt_live.auth``, which on the native client also offers ``nous`` (Nous credits)."""
    return live_auth.auth_preference(live, live_auth.AUTH_MODES_WITH_NOUS)


def native_access(voice: dict[str, Any]) -> dict[str, Any]:
    """Native readiness under ``voice.gpt_live.auth`` (unset = auto: the ChatGPT sign-in first, then
    the key, then a paid Nous account). The native client discloses ``source`` before a call and
    bills exactly that kind; a Nous sign-in alone makes ``next`` the Nous credits."""
    live = _live_section(voice)
    preference = _native_preference(live)
    sign_in, key, nous = _status_sign_in(), _api_key(live), live_nous.nous_login(True)
    return {**live_auth.access_status(ACCESS, preference, sign_in, key, NO_CREDENTIAL_REASON, nous),
            "next": live_auth.next_kind(preference, sign_in, key, nous)}


def require_native_billing(kind: str) -> None:
    """A native GPT-Live call (``gpt-live`` bills the key, ``chatgpt-live`` the sign-in,
    ``nous-live`` the Nous credits) must be one ``voice.gpt_live.auth`` allows: the per-engine
    choice pins one source and nothing overrides it."""
    live_auth.require_billing(ACCESS, _native_preference(_live_section()), kind)


def nous_live_status(voice: dict[str, Any]) -> dict[str, Any]:
    """Readiness of GPT-Live on the Nous credits (the ``nous-live`` engine): a paid Nous login on
    the ``openai-live`` route that ``voice.gpt_live.auth`` allows (auto or nous)."""
    live = _live_section(voice)
    preference = _native_preference(live)
    status = live_auth.access_status(ACCESS, live_auth.AUTH_NOUS, None, None, NO_NOUS_REASON,
                                     live_nous.nous_login(True))
    if status["available"] and live_auth.KIND_NOUS not in live_auth.kinds(preference):
        status = {**status, "available": False, "source": None,
                  "reason": f"GPT-Live is set to {preference.replace('_', ' ')} in {ACCESS.config_key}"}
    return {**status, "auth": preference, "model": str(live.get("model") or DEFAULT_LIVE_MODEL),
            "voice": str(live.get("voice") or DEFAULT_LIVE_VOICE)}


def _browser_history(history: Optional[list]) -> list[dict]:
    """Keep recent user and assistant text in the two supported message shapes."""
    items = []
    for turn in (history or [])[-16:]:
        if not isinstance(turn, dict) or turn.get("role") not in ("user", "assistant"):
            continue
        role = turn["role"]
        kind = "input_text" if role == "user" else "output_text"
        content = turn.get("content")
        if not isinstance(content, list):
            continue
        parts = [
            {"type": kind, "text": part["text"][:750]}
            for part in content[:8] if isinstance(part, dict) and part.get("type") == kind
            and isinstance(part.get("text"), str)
        ]
        items.append({"type": "message", "role": role, "content": parts})
    return items


def build_session_config(history: Optional[list] = None) -> dict[str, Any]:
    """The ``session`` object for ``POST /v1/live/sessions`` (client delegation, WebRTC — the
    transport negotiates the audio format, so none is set)."""
    voice = voice_section()
    live = _live_section(voice)
    config: dict[str, Any] = {
        "model": str(live.get("model") or DEFAULT_LIVE_MODEL),
        "instructions": live_instructions(live, voice),
        "audio": {"output": {"voice": str(live.get("voice") or DEFAULT_LIVE_VOICE)}},
        "delegation": {"type": "client"},
    }
    if items := _browser_history(history):
        config["input"] = items
    return config


def chatgpt_live_status(voice: dict[str, Any]) -> dict[str, Any]:
    return {
        **live_auth.access_status(ACCESS, live_auth.AUTH_SUBSCRIPTION, _status_sign_in(), None,
                                  NO_CREDENTIAL_REASON),
        "model": CHATGPT_LIVE_MODEL,
        "voice": _chatgpt_voice(_live_section(voice)),
    }


def chatgpt_session_config(config: Optional[dict[str, Any]] = None) -> dict[str, Any]:
    """Build the media-independent fields accepted by the Codex subscription exchange."""
    session = {**(config if config is not None else build_session_config()), "model": CHATGPT_LIVE_MODEL}
    session.pop("audio", None)
    # The Codex call accepts the SDP with ``store`` present but never activates it: ICE checks
    # go unanswered and the voice ends with a generic provider error. Codex never sends it.
    session.pop("store", None)
    if voice := _chatgpt_voice(_live_section()):
        session["audio"] = {"output": {"voice": voice}}
    return session


def _validate_offer(sdp_offer: str) -> None:
    if not sdp_offer.strip() or len(sdp_offer.encode("utf-8", "replace")) > _SDP_LIMIT:
        raise ValueError("An SDP offer of at most 256 KiB is required")


def _chatgpt_call(cred: LiveCredential, sdp_offer: str, session: dict[str, Any]) -> dict[str, Any]:
    # A Codex pool can also hold credentials for a custom inference gateway.
    if cred.base_url.rstrip("/") != DEFAULT_CODEX_BASE_URL:
        raise live_auth.LiveOriginError("ChatGPT Voice requires the ChatGPT Codex endpoint")
    initial_items = session.get("input")
    setup = {k: v for k, v in session.items() if k != "input"}
    if initial_items:
        setup["initial_items"] = initial_items
    call_id = str(uuid.uuid4())
    req = urllib.request.Request(
        f"{DEFAULT_CODEX_BASE_URL}/realtime/calls?{_CHATGPT_CALL_QUERY}", method="POST",
        data=json.dumps({"sdp": sdp_offer, "session": setup}).encode("utf-8"),
        headers={**codex_cloudflare_headers(cred.bearer, base_url=DEFAULT_CODEX_BASE_URL),
                 "Authorization": f"Bearer {cred.bearer}", "Content-Type": "application/json",
                 "OpenAI-Alpha": "quicksilver=v2", "session-id": call_id, "thread-id": call_id,
                 "x-session-id": call_id})
    try:
        with open_credentialed_url(req, timeout=15) as resp:
            answer = resp.read(_SDP_LIMIT + 1)
            location = str(resp.headers.get("Location") or "")
    except urllib.error.HTTPError as exc:
        exc.close()
        raise live_auth.VendorRefusal(exc.code) from None
    if len(answer) > _SDP_LIMIT or not answer.startswith(b"v=0"):
        raise RuntimeError("ChatGPT Voice returned an invalid SDP answer")
    provider_id = location.rstrip("/").rsplit("/", 1)[-1]
    return {**_answer(provider_id, answer.decode("utf-8"), default_id=call_id), "protocol": CHATGPT_WIRE_PROTOCOL}


def _answer(session_id, answer, *, default_id=""):
    if not isinstance(answer, str) or not answer.startswith("v=0") or len(answer.encode("utf-8")) > _SDP_LIMIT:
        raise RuntimeError("Live Voice returned an invalid SDP answer")
    if not isinstance(session_id, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{1,128}", session_id):
        session_id = default_id
    return {"session": {"id": session_id}, "transport": {"type": "webrtc", "sdp": answer}}


def create_chatgpt_webrtc_session(
    sdp_offer: str, *, config: Optional[dict[str, Any]] = None, history: Optional[list] = None,
) -> dict[str, Any]:
    """Exchange SDP on the current profile's ChatGPT subscription only."""
    _validate_offer(sdp_offer)
    cred = _chatgpt_sign_in(False)
    if cred is None:
        raise MissingLiveCredential("ChatGPT Voice requires a ChatGPT sign-in")
    session = config if config is not None else chatgpt_session_config(build_session_config(history))
    return live_auth.open_selected(ACCESS, cred, lambda selected: _chatgpt_call(selected, sdp_offer, session))


def nous_session_config(config: dict[str, Any]) -> dict[str, Any]:
    """The native GPT-Live config in the WebRTC ``/live/sessions`` shape the Nous route takes: the
    transport negotiates the audio format, and the gateway owns retention."""
    session = {key: value for key, value in config.items() if key != "store"}
    voice = ((config.get("audio") or {}).get("output") or {}).get("voice")
    session["audio"] = {"output": {"voice": voice or DEFAULT_LIVE_VOICE}}
    return session


def open_nous_webrtc_session(sdp_offer: str, session: dict[str, Any]) -> tuple[dict[str, Any], LiveCredential]:
    """Exchange SDP on the profile's Nous credits only. Returns the answer and the credential it
    opened with (hang-up closes the gateway session with that account: ``live_nous.release_session``)."""
    _validate_offer(sdp_offer)
    cred = live_nous.nous_login(False)
    if cred is None:
        raise MissingLiveCredential(NO_NOUS_REASON)
    result = live_auth.open_selected(ACCESS, cred, lambda selected: live_nous.open_session(selected, sdp_offer, session))
    return result, cred


def _api_session(cred: LiveCredential, sdp_offer: str, history: Optional[list]) -> dict[str, Any]:
    # Preserve explicitly configured browser-compatible endpoints. Ambient OpenAI keys are
    # restricted to OpenAI, and the native socket always uses its fixed OpenAI origin.
    try:
        url = urllib.parse.urlsplit(cred.base_url)
        safe = (url.scheme == "https" and bool(url.hostname) and url.port != 0
                and url.username is None and not url.query and not url.fragment)
        allowed = safe and (cred.source == SOURCE_CONFIG or (
            url.hostname == "api.openai.com" and url.port in (None, 443) and url.path == "/v1"
        ))
    except ValueError:
        allowed = False
    if not allowed:
        raise live_auth.LiveOriginError("GPT-Live requires a valid HTTPS endpoint and its own key")
    body = json.dumps({
        "session": build_session_config(history),
        "transport": {"type": "webrtc", "sdp": sdp_offer},
    }).encode("utf-8")
    req = urllib.request.Request(
        f"{cred.base_url}/live/sessions", data=body, method="POST",
        headers={"Authorization": f"Bearer {cred.bearer}", "Content-Type": "application/json"})
    try:
        with open_credentialed_url(req, timeout=15) as resp:
            result = json.loads(resp.read(2 * _SDP_LIMIT))
        session = result.get("session")
        return _answer(session.get("id") if isinstance(session, dict) else None, result["transport"]["sdp"])
    except urllib.error.HTTPError as exc:
        with exc:
            raise live_auth.VendorRefusal(exc.code, exc.read(4096).decode("utf-8", "replace")) from None


def create_webrtc_session(sdp_offer: str, history: Optional[list] = None) -> dict[str, Any]:
    """Choose the browser billing source before exchanging SDP."""
    _validate_offer(sdp_offer)
    live = _live_section()
    preference = _browser_preference(live)
    use_subscription = preference == live_auth.AUTH_SUBSCRIPTION or (
        preference == live_auth.AUTH_AUTO
        and bool(_chatgpt_sign_in(True) or live_auth.scoped_sign_in_tokens("openai-codex"))
    )
    if use_subscription:
        return create_chatgpt_webrtc_session(sdp_offer, history=history)
    key = _api_key(live)
    if key is None:
        raise MissingLiveCredential("GPT-Live needs an OpenAI API key")
    return live_auth.open_selected(ACCESS, key, lambda cred: _api_session(cred, sdp_offer, history))
