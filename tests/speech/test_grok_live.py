"""Grok Voice credentials: under ``voice.grok_live.auth: auto`` a SuperGrok / X Premium+ sign-in
mints the realtime client secret using a single billing source; ``subscription`` / ``api_key`` pin one credential.

The real ``resolve_xai_http_credentials`` runs; only the xAI OAuth pool row and the mint HTTP call
are stand-ins, and the assertions are on the bearer each mint request carried.
"""

from __future__ import annotations

import json
import urllib.error
from types import SimpleNamespace

import pytest

from speech.voice import grok_live, live_auth, live_policy

OAUTH = "supergrok-oauth-bearer"
API_KEY = "xai-paid-api-key"
REFRESHED = "supergrok-refreshed-bearer"


class _Resp:
    def __init__(self, payload):
        self._raw = json.dumps(payload).encode()

    def read(self, *_a):
        return self._raw

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        return False


@pytest.fixture
def xai(tmp_path, monkeypatch):
    """A signed-in xAI OAuth pool and an ``XAI_API_KEY``; ``xai.refuse`` maps a bearer to the status
    xAI answers it with (400 "Incorrect API key provided" for an unknown or expired one, 429 for a
    spent allowance)."""
    from hermes_cli.config import invalidate_env_cache

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setenv("XAI_API_KEY", API_KEY)
    invalidate_env_cache()
    row = SimpleNamespace(access_token=OAUTH, runtime_api_key=None, runtime_base_url=None, base_url="")
    fresh = SimpleNamespace(access_token=REFRESHED, runtime_api_key=None, runtime_base_url=None, base_url="")
    selected = []
    pool = SimpleNamespace(select=lambda: selected.append(1) or row, peek=lambda **_kw: row,
                           try_refresh_matching=lambda hint: fresh if hint == OAUTH else None)
    monkeypatch.setattr("agent.credential_pool.load_pool", lambda pid: pool if pid == "xai-oauth" else None)
    state = SimpleNamespace(sent=[], refuse={}, selected=selected)

    def mint(req, timeout=0):
        bearer = req.headers["Authorization"].removeprefix("Bearer ")
        state.sent.append(bearer)
        if bearer in state.refuse:
            raise urllib.error.HTTPError(req.full_url, state.refuse[bearer], "Refused", {}, None)
        return _Resp({"value": f"secret-for-{bearer}", "expires_at": 1})

    monkeypatch.setattr(grok_live, "open_credentialed_url", mint)
    monkeypatch.setattr(live_policy, "voice_section", dict)
    yield state
    invalidate_env_cache()


@pytest.mark.parametrize("grok, source, minted", [
    ({}, "SuperGrok sign-in", OAUTH),
    ({"auth": "subscription"}, "SuperGrok sign-in", OAUTH),
    ({"auth": "api_key"}, "xAI API key", API_KEY),
    # A key set for this engine is still the API key: auto tries the subscription first.
    ({"api_key": "inline-config-key"}, "SuperGrok sign-in", OAUTH),
    ({"api_key": "inline-config-key", "auth": "api_key"}, "voice.grok_live.api_key", "inline-config-key"),
])
def test_auth_preference_picks_the_credential_status_and_mint_use(xai, grok, source, minted):

    voice = {"grok_live": grok}
    status = grok_live.grok_live_status(voice)
    assert (status["available"], status["source"], status["auth"]) == (True, source, grok.get("auth", "auto"))
    assert status["credentials"] == {"subscription": True, "api_key": True}
    assert not {OAUTH, API_KEY, "inline-config-key"} & set(json.dumps(status).split('"'))

    session = grok_live.create_grok_session(voice)
    assert xai.sent == [minted]
    assert session["token"] == f"secret-for-{minted}" and "auth_fallback" not in session


def test_native_grok_bills_only_the_disclosed_api_key(xai):
    grok_live.create_grok_session({}, native=True)
    assert xai.sent == [API_KEY]
    with pytest.raises(grok_live.MissingLiveCredential):
        grok_live.create_grok_session({"grok_live": {"auth": "subscription"}}, native=True)
    assert xai.sent == [API_KEY]


@pytest.mark.parametrize("auth", ["auto", "subscription"])
def test_native_grok_bills_the_disclosed_supergrok_plan_and_never_the_key(xai, auth):
    """Subscription first: a native call that disclosed the SuperGrok plan mints on the sign-in, and
    a refused or spent plan never falls through to the paid key."""
    voice = {"grok_live": {"auth": auth}}
    assert grok_live.native_access(voice)["next"] == live_auth.KIND_SUBSCRIPTION
    grok_live.create_grok_session(voice, native=True, billing="subscription")
    assert xai.sent == [OAUTH]
    xai.refuse = {OAUTH: 429}
    with pytest.raises(live_auth.LiveAllowance):
        grok_live.create_grok_session(voice, native=True, billing="subscription")
    assert xai.sent == [OAUTH, OAUTH]


def test_native_grok_refuses_a_plan_the_profile_pinned_to_its_key(xai):
    voice = {"grok_live": {"auth": "api_key"}}
    assert grok_live.native_access(voice)["next"] == live_auth.KIND_API_KEY
    with pytest.raises(live_auth.BillingChoice):
        grok_live.create_grok_session(voice, native=True, billing="subscription")
    assert xai.sent == []


@pytest.mark.parametrize("status, tried", [
    (400, [OAUTH]), (403, [OAUTH, REFRESHED]), (429, [OAUTH])])
def test_refused_or_spent_sign_in_never_uses_the_api_key(xai, caplog, status, tried):
    xai.refuse = {OAUTH: status, REFRESHED: status}
    expected = live_auth.LiveAllowance if status == 429 else RuntimeError
    with pytest.raises(expected):
        grok_live.create_grok_session({})
    assert xai.sent == tried
    assert OAUTH not in caplog.text and API_KEY not in caplog.text


def test_a_pinned_sign_in_stays_on_its_billing_source(xai):
    xai.refuse = {OAUTH: 429}
    with pytest.raises(live_auth.LiveAllowance):
        grok_live.create_grok_session({"grok_live": {"auth": "subscription"}})
    assert xai.sent == [OAUTH]


def test_a_sign_in_xai_rejects_as_stale_is_refreshed_once(xai):
    """A 401/403 on the sign-in forces one token refresh and retries on the subscription, so a
    token xAI revoked early is not billed to the API key; a 400 (bad bearer) is not retried."""
    xai.refuse = {OAUTH: 401}
    session = grok_live.create_grok_session({})
    assert xai.sent == [OAUTH, REFRESHED]
    assert session["token"] == f"secret-for-{REFRESHED}" and "auth_fallback" not in session

    xai.sent.clear()
    xai.refuse = {OAUTH: 400}
    with pytest.raises(RuntimeError):
        grok_live.create_grok_session({})
    assert xai.sent == [OAUTH]


def test_status_and_key_only_calls_never_refresh_the_sign_in(xai):
    """Status peeks at the sign-in; ``auth: api_key`` never resolves it, so neither can stall on a
    token refresh the call does not use."""
    for auth in ("auto", "subscription", "api_key"):
        assert grok_live.grok_live_status({"grok_live": {"auth": auth}})["credentials"]["subscription"] is True
    grok_live.create_grok_session({"grok_live": {"auth": "api_key"}})
    assert xai.selected == [] and xai.sent == [API_KEY]
