"""``/api/audio/voice-live/{status,session}`` answer under the TALKED-TO profile's keys.

The default profile has only an OpenAI key, profile ``b`` only an xAI key (and the greeting off).
``?profile=b`` must see b's engines and mint its selected Grok session with b's key; the
unscoped call must see the default profile's. A leak either way would bill (or fail) the wrong
account.
"""

from __future__ import annotations

import asyncio
import json

import httpx
import pytest

pytest.importorskip("fastapi")

DEFAULT_OPENAI = "sk-default-only-0001"
B_XAI = "xai-b-only-0002"
_VENDOR_KEYS = ("OPENAI_API_KEY", "VOICE_TOOLS_OPENAI_KEY", "XAI_API_KEY", "GEMINI_LIVE_API_KEY",
                "GEMINI_API_KEY", "GOOGLE_API_KEY")


@pytest.fixture
def two_profiles(tmp_path, monkeypatch):
    root = tmp_path / "hermes_home"
    b = root / "profiles" / "b"
    b.mkdir(parents=True)
    (root / ".env").write_text(f"OPENAI_API_KEY={DEFAULT_OPENAI}\n", encoding="utf-8")
    (b / ".env").write_text(f"XAI_API_KEY={B_XAI}\n", encoding="utf-8")
    (root / "config.yaml").write_text("voice:\n  voice_chat_mode: auto\n", encoding="utf-8")
    (b / "config.yaml").write_text("voice:\n  voice_chat_mode: auto\n  greeting: false\n", encoding="utf-8")
    monkeypatch.setenv("HERMES_HOME", str(root))
    for name in _VENDOR_KEYS:
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("OPENAI_API_KEY", DEFAULT_OPENAI)  # the server process loaded its own .env
    from agent import secret_scope
    from tui_gateway import launch_profile_policy as lpp
    monkeypatch.setattr(secret_scope, "_MULTIPLEX_ACTIVE", False)
    monkeypatch.setattr(lpp, "_snapshot", None)
    return root, b


@pytest.fixture
def client(two_profiles):
    from hermes_cli.web_server import _SESSION_HEADER_NAME, _SESSION_TOKEN, app
    def request(method, path, **kwargs):
        async def run():
            transport = httpx.ASGITransport(app=app)
            async with httpx.AsyncClient(transport=transport, base_url="http://testserver",
                                         headers={_SESSION_HEADER_NAME: _SESSION_TOKEN}) as session:
                return await asyncio.wait_for(session.request(method, path, **kwargs), 10)
        return asyncio.run(run())
    return request


def test_status_reports_each_profiles_own_engines(client):
    mine = client("GET", "/api/audio/voice-live/status").json()
    theirs = client("GET", "/api/audio/voice-live/status?profile=b").json()

    assert (mine["selected"], mine["mode"], mine["greeting"]) == ("auto", "chained", True)
    assert mine["engines"]["gpt-live"]["available"] is True
    assert mine["engines"]["grok-live"]["available"] is False

    assert (theirs["selected"], theirs["mode"], theirs["greeting"]) == ("auto", "chained", False)
    assert theirs["engines"]["gpt-live"]["available"] is False
    assert theirs["engines"]["grok-live"]["available"] is True
    assert DEFAULT_OPENAI not in json.dumps(theirs) and B_XAI not in json.dumps(theirs)


def test_session_mints_with_the_talked_to_profiles_key(client, monkeypatch):
    from speech.voice import grok_live

    bearers = []

    class _Resp:
        def read(self, *_a):
            return json.dumps({"value": "ephemeral-b", "expires_at": 1}).encode()

        def __enter__(self):
            return self

        def __exit__(self, *_exc):
            return False

    def mint(req, timeout=0):
        bearers.append(req.get_header("Authorization"))
        return _Resp()

    monkeypatch.setattr(grok_live, "open_credentialed_url", mint)

    resp = client("POST", "/api/audio/voice-live/session?profile=b", json={"engine": "grok-live"})
    assert resp.status_code == 200, resp.text
    body = resp.json()
    assert bearers == [f"Bearer {B_XAI}"]
    assert (body["engine"], body["token"], body["greeting"]) == ("grok-live", "ephemeral-b", "")
    assert B_XAI not in resp.text

    # The default profile has no xAI credential: refused as "not configured", before any mint.
    refused = client("POST", "/api/audio/voice-live/session", json={"engine": "grok-live"})
    assert refused.status_code == 503
    assert bearers == [f"Bearer {B_XAI}"]


def test_session_route_rejects_an_unknown_engine(client):
    assert client("POST", "/api/audio/voice-live/session", json={"engine": "carrier-pigeon"}).status_code == 400



@pytest.mark.parametrize("engine, auth", [("chatgpt-live", "api_key"), ("gpt-live", "auto")])
def test_subscription_allowance_on_web_refuses_before_any_metered_attempt(
    client, two_profiles, monkeypatch, caplog, engine, auth
):
    import io
    import urllib.error

    from speech.voice import live_webrtc

    _, served = two_profiles
    (served / "config.yaml").write_text(f"voice:\n  gpt_live:\n    auth: {auth}\n    api_key: fixture-paid\n")
    token = "fixture-served-sign-in"
    (served / "auth.json").write_text(json.dumps({"version": 1, "providers": {
        "openai-codex": {"tokens": {"access_token": token, "refresh_token": "fixture-refresh"}},
    }}))
    monkeypatch.setattr("hermes_cli.auth_codex.resolve_codex_runtime_credentials",
                        lambda **_: {"provider": "openai-codex", "api_key": token,
                                     "base_url": "https://chatgpt.com/backend-api/codex"})
    sent = []

    def refuse(request, **_):
        sent.append(request.full_url)
        raise urllib.error.HTTPError(request.full_url, 429, "private-vendor", {},
                                     io.BytesIO(b"private-vendor: fixture-served-sign-in"))

    monkeypatch.setattr(live_webrtc, "open_credentialed_url", refuse)
    response = client("POST", "/api/audio/voice-live/session?profile=b", json={"engine": engine, "sdp": "v=0\r\n"})
    assert response.status_code == 429
    assert response.json() == {"detail": {"kind": "allowance"}}
    assert len(sent) == 1 and sent[0].startswith("https://chatgpt.com/backend-api/codex/realtime/calls?")
    assert "private-vendor" not in caplog.text and token not in caplog.text
