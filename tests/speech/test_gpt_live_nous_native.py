"""GPT-Live on Nous Portal credits (upstream #169675) on Pantheon's native voice path.

Pantheon keeps one engine per billing source (``gpt-live`` the API key, ``chatgpt-live`` the
ChatGPT plan) and a call bills exactly the source it disclosed. The Nous credits are the
``nous-live`` engine and ``voice.gpt_live.auth: nous``; under ``auto`` they come after the user's
own credentials, and a Nous sign-in alone makes live voice the default. Pantheon's own default
holds without a Nous sign-in, and an explicit choice always wins.
"""

from __future__ import annotations

import io
import json
import urllib.error

import pytest

from speech.voice import live_auth, live_engines, live_nous, live_policy, live_webrtc
from speech.voice.live_auth import LiveCredential

_GATEWAY = "https://tool-gateway.example/api/passthrough/openai-live"
_NOUS = LiveCredential("nous-token-fixture", f"{_GATEWAY}/v1", live_auth.KIND_NOUS, live_nous.SOURCE_NOUS)
_CHATGPT = LiveCredential("chatgpt-token-fixture", "https://chatgpt.com/backend-api/codex",
                          live_auth.KIND_SUBSCRIPTION, live_webrtc.SOURCE_CHATGPT)
_KEY = LiveCredential("sk-fixture", "https://api.openai.com/v1", live_auth.KIND_API_KEY,
                      live_webrtc.SOURCE_API_KEY, "OPENAI_API_KEY")


@pytest.fixture
def held(monkeypatch):
    """Which GPT-Live credentials the profile holds; each test sets ``held.kinds``."""
    state = type("Held", (), {"kinds": set()})()
    monkeypatch.setattr(live_webrtc, "_status_sign_in",
                        lambda: _CHATGPT if "subscription" in state.kinds else None)
    monkeypatch.setattr(live_webrtc, "_chatgpt_sign_in",
                        lambda _read_only: _CHATGPT if "subscription" in state.kinds else None)
    monkeypatch.setattr(live_webrtc, "_api_key", lambda _live: _KEY if "api_key" in state.kinds else None)
    monkeypatch.setattr(live_nous, "nous_login", lambda _read_only: _NOUS if "nous" in state.kinds else None)
    return state


def _config(monkeypatch, voice):
    for module in (live_engines, live_webrtc, live_policy):
        monkeypatch.setattr(module, "voice_section", lambda: voice)


@pytest.mark.parametrize("kinds, auth, expected", [
    # A Nous sign-in alone: the next GPT-Live call runs on the Nous credits.
    ({"nous"}, None, "nous"),
    # The user's own credentials come first under auto.
    ({"nous", "api_key"}, None, "api_key"),
    ({"nous", "subscription", "api_key"}, None, "subscription"),
    # An explicit pick always wins.
    ({"nous", "api_key"}, "nous", "nous"),
    ({"nous"}, "api_key", None),
    ({"nous"}, "subscription", None),
    # No Nous sign-in: Pantheon's behaviour is unchanged.
    ({"api_key"}, None, "api_key"),
    (set(), None, None),
])
def test_native_access_names_the_nous_credits_after_the_users_own(held, kinds, auth, expected):
    held.kinds = kinds
    voice = {"gpt_live": {"auth": auth}} if auth else {}
    access = live_webrtc.native_access(voice)
    assert access["next"] == expected
    assert access["credentials"]["nous"] is ("nous" in kinds)
    assert access["source"] == ({"nous": live_nous.SOURCE_NOUS, "api_key": live_webrtc.SOURCE_API_KEY,
                                 "subscription": live_webrtc.SOURCE_CHATGPT}.get(expected))
    assert "token-fixture" not in json.dumps(access) and "sk-fixture" not in json.dumps(access)


@pytest.mark.parametrize("kinds, mode, expected", [
    ({"nous"}, "auto", "nous-live"),  # signing in to Nous makes live voice the default
    ({"nous", "subscription"}, "auto", "chatgpt-live"),  # the user's own plan first
    ({"nous", "api_key"}, "auto", "nous-live"),  # a metered key is never auto's pick
    (set(), "auto", "chained"),  # not signed in to Nous: Pantheon's own default
    ({"api_key"}, "auto", "chained"),
    ({"nous"}, "gpt-live", "gpt-live"),  # an explicit engine choice always wins
    ({"nous"}, "chained", "chained"),
])
def test_auto_mounts_gpt_live_on_nous_after_a_nous_sign_in(held, kinds, mode, expected):
    held.kinds = kinds
    status = live_engines.resolve_voice_live_status({"voice_chat_mode": mode})
    assert status["mode"] == expected


def test_a_pinned_gpt_live_credential_keeps_nous_live_from_starting(held):
    held.kinds = {"nous"}
    row = live_webrtc.nous_live_status({"gpt_live": {"auth": "api_key"}})
    assert row["available"] is False and "voice.gpt_live.auth" in row["reason"]
    assert live_webrtc.nous_live_status({"gpt_live": {"auth": "nous"}})["available"] is True
    assert live_engines.normalize_voice_chat_mode("nous") == "nous-live"


def test_the_native_billing_choice_pins_the_nous_credits(monkeypatch):
    _config(monkeypatch, {"gpt_live": {"auth": "api_key"}})
    with pytest.raises(live_auth.BillingChoice):
        live_webrtc.require_native_billing(live_auth.KIND_NOUS)
    _config(monkeypatch, {"gpt_live": {"auth": "nous"}})
    live_webrtc.require_native_billing(live_auth.KIND_NOUS)
    with pytest.raises(live_auth.BillingChoice):
        live_webrtc.require_native_billing(live_auth.KIND_API_KEY)


class _Resp:
    def __init__(self, payload, status=200):
        self._raw = json.dumps(payload).encode()
        self.status = status

    def read(self, *_a):
        return self._raw

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        return False


def test_the_call_opens_on_the_nous_gateway_with_the_nous_token(held, monkeypatch):
    held.kinds = {"nous"}
    sent = []

    def gateway(req, timeout=0):
        sent.append((req.full_url, req.get_header("Authorization"), json.loads(req.data)))
        return _Resp({"session": {"id": "nous_sess_1"}, "transport": {"type": "webrtc", "sdp": "v=0 answer"}})

    monkeypatch.setattr(live_nous, "open_credentialed_url", gateway)
    native = {"model": "gpt-live-1.1", "store": False, "delegation": {"type": "client"}, "instructions": "x",
              "audio": {"format": {"type": "audio/pcm", "rate": 24000}, "output": {"voice": "marin"}}, "input": []}
    result, cred = live_webrtc.open_nous_webrtc_session("v=0 offer", live_webrtc.nous_session_config(native))

    assert result == {"session": {"id": "nous_sess_1"}, "transport": {"type": "webrtc", "sdp": "v=0 answer"}}
    assert cred is _NOUS
    url, bearer, body = sent[0]
    assert url == f"{_GATEWAY}/v1/live/sessions"
    assert bearer == "Bearer nous-token-fixture"
    # The WebRTC shape: the transport negotiates the audio format; the gateway owns retention.
    assert body["session"]["audio"] == {"output": {"voice": "marin"}} and "store" not in body["session"]
    assert body["session"]["delegation"] == {"type": "client"}
    assert body["transport"] == {"type": "webrtc", "sdp": "v=0 offer"}


@pytest.mark.parametrize("status, error, words", [
    (402, live_auth.LiveAllowance, "out of Nous credits"),
    (403, live_auth.NousRefused, "paid Nous subscription"),
    (429, live_auth.NousRefused, "too many live calls"),
    (401, live_auth.NousRefused, "hermes auth add nous"),
])
def test_a_nous_refusal_says_why_and_the_way_out(held, monkeypatch, status, error, words):
    held.kinds = {"nous"}

    def refuse(req, timeout=0):
        raise urllib.error.HTTPError(req.full_url, status, "Refused", {}, io.BytesIO(b"private-detail"))

    monkeypatch.setattr(live_nous, "open_credentialed_url", refuse)
    with pytest.raises(error) as failure:
        live_webrtc.open_nous_webrtc_session("v=0 offer", {"model": "gpt-live-1.1"})
    assert words in str(failure.value)
    assert "private-detail" not in str(failure.value)
    if error is live_auth.NousRefused:
        assert failure.value.status == status


def test_no_nous_login_is_a_missing_credential(held):
    held.kinds = set()
    with pytest.raises(live_policy.MissingLiveCredential):
        live_webrtc.open_nous_webrtc_session("v=0 offer", {})


@pytest.mark.parametrize("answer, outcome", [
    (200, live_nous.RELEASE_CONFIRMED), (202, live_nous.RELEASE_HANDED_OFF), (404, live_nous.RELEASE_UNCONFIRMED),
])
def test_hang_up_closes_the_gateway_session_once_with_the_opening_account(monkeypatch, answer, outcome):
    closed = []

    def gateway(req, timeout=0):
        closed.append((req.full_url, req.get_header("Authorization")))
        if answer == 404:
            raise urllib.error.HTTPError(req.full_url, 404, "Not found", {}, io.BytesIO(b""))
        return _Resp({}, status=answer)

    monkeypatch.setattr(live_nous, "open_credentialed_url", gateway)
    # Another account is signed in now: the close keeps the token of the account that opened it.
    monkeypatch.setattr(live_nous.managed_tool_gateway, "read_nous_access_token", lambda: "someone-else")
    monkeypatch.setattr(live_nous.nous_account, "nous_token_account",
                        lambda token: {"nous-token-fixture": "user_a:", "someone-else": "user_b:"}.get(token))

    assert live_nous.release_session(_NOUS, "nous_sess/1") == outcome
    assert closed == [(f"{_GATEWAY}/v1/live/sessions/nous_sess%2F1/close", "Bearer nous-token-fixture")]
    assert live_nous.release_session(_NOUS, "") == live_nous.RELEASE_UNCONFIRMED and len(closed) == 1


def test_a_long_call_closes_with_the_same_accounts_refreshed_token(monkeypatch):
    seen = []
    monkeypatch.setattr(live_nous, "open_credentialed_url",
                        lambda req, timeout=0: seen.append(req.get_header("Authorization")) or _Resp({}))
    monkeypatch.setattr(live_nous.managed_tool_gateway, "read_nous_access_token", lambda: "refreshed")
    monkeypatch.setattr(live_nous.nous_account, "nous_token_account", lambda token: "user_a:")
    live_nous.release_session(_NOUS, "nous_sess_1")
    assert seen == ["Bearer refreshed"]


def test_settings_accept_nous_for_gpt_live_only():
    from gateway.session_tui_config import _set_live_voice_auth
    from persistence.core.errors import AuthorityRefusal

    cfg = {}
    assert _set_live_voice_auth(cfg, "voice.gpt_live.auth", "nous")[0] == {"value": "nous"}
    assert cfg["voice"]["gpt_live"]["auth"] == "nous"
    with pytest.raises(AuthorityRefusal):
        _set_live_voice_auth(cfg, "voice.grok_live.auth", "nous")


def test_the_chatgpt_call_never_carries_store(monkeypatch):
    # The Codex call stalls (unanswered ICE, then "provider_error") when the session has ``store``.
    monkeypatch.setattr(live_webrtc, "_live_section", lambda *_a: {})
    native = {"model": "gpt-live-1.1", "store": False, "delegation": {"type": "client"}, "instructions": "x",
              "audio": {"format": {"type": "audio/pcm", "rate": 24000}, "output": {"voice": "marin"}}, "input": []}
    session = live_webrtc.chatgpt_session_config(native)

    assert "store" not in session and "store" in native
    assert session["model"] == live_webrtc.CHATGPT_LIVE_MODEL
    assert session["delegation"] == {"type": "client"} and session["instructions"] == "x"
