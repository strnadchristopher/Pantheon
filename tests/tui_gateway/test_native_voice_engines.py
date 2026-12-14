"""Run native voice engine selection through the authenticated gateway with offline vendors."""

import asyncio
import base64
import io
import json
import os
import struct
import sys
import threading
from types import SimpleNamespace
from urllib.error import HTTPError

import pytest

from gateway.session_contract import SessionActor
from hermes_constants import get_hermes_home
from speech.voice import elevenlabs_live, gemini_live, grok_live, live_webrtc
from tests.tui_gateway.test_native_live_voice import Peer, Provider
from tui_gateway import native_voice, server, ws


def test_gemini_untimed_late_events_cannot_target_a_new_utterance():
    from unittest.mock import AsyncMock
    from speech.voice.native_gemini import GeminiVoice

    async def scenario():
        stream = GeminiVoice(AsyncMock(), {})
        def utterance():
            for _ in range(10):
                stream.clock.feed(struct.pack("<480h", *([5000] * 480)))
            for _ in range(36):
                stream.clock.feed(bytes(960))

        utterance()
        utterance()
        await stream.receive({"toolCall": {"functionCalls": [{"name": "ask_hermes", "id": "late"}]}})
        await stream.receive({"serverContent": {"inputTranscription": {"text": "Answer option two.", "finished": True},
                                               "turnComplete": True}})
        assert not stream.events
        utterance()
        await stream.receive({"serverContent": {"inputTranscription": {"text": "New request", "finished": True},
                                               "turnComplete": True}})
        assert [event["delta"] for event in stream.events] == ["New request"]

    asyncio.run(scenario())


@pytest.mark.parametrize("engine", ["grok-live", "gemini-live"])
def test_hermes_answer_drops_a_progress_line_still_waiting_for_the_voice(engine):
    """Upstream #168833: a progress line queued while the voice talked ran once Hermes' answer had
    been read, and the voice restated the answer from it. The answer arriving drops what waits."""
    from unittest.mock import AsyncMock
    from speech.voice.native_gemini import GeminiVoice
    from speech.voice.native_realtime import RealtimeVoice

    def update(kind, content, **extra):
        return {"type": kind, "delegation_id": "call", "content": content, **extra}

    async def scenario():
        socket = AsyncMock()
        if engine == "gemini-live":
            stream = GeminiVoice(socket, {})
            stream.busy = True
        else:
            stream = RealtimeVoice(socket, {}, eleven=False)
            stream.user_speaking = True
        await stream.append(update("session.thinking.append", "The agent is using a tool."))
        await stream.append(update("session.commentary.append", "Approval is waiting in the chat."))
        await stream.append(update("session.commentary.append", "Lisbon is warmest.", final=True))
        assert [event["content"] for event in stream.appends] == ["Lisbon is warmest."]
        if engine == "gemini-live":
            stream.busy = False
        else:
            stream.user_speaking = False
        await stream._drain_appends()
        sent = [json.loads(call.args[0]) for call in socket.send.await_args_list]
        assert len(sent) == 1 and "Lisbon is warmest." in json.dumps(sent[0])
        assert "using a tool" not in json.dumps(sent)

    asyncio.run(scenario())


@pytest.mark.parametrize("engine", ["grok-live", "gemini-live"])
def test_a_replaced_request_drops_its_result_still_waiting_behind_the_voice(engine):
    """Upstream #169021: the Paris answer waited behind the voice's turn as the user said "swap
    Paris for Rome" and was read anyway. The client's drop_queued drops it; Gemini, which cannot
    be cancelled, is told a result it is already reading predates the change."""
    from unittest.mock import AsyncMock
    from speech.voice.native_gemini import GeminiVoice
    from speech.voice.native_realtime import RealtimeVoice

    async def scenario():
        socket = AsyncMock()
        gemini = engine == "gemini-live"
        stream = GeminiVoice(socket, {}) if gemini else RealtimeVoice(socket, {}, eleven=False)
        if gemini:
            await stream.append({"type": "session.commentary.append", "delegation_id": "a",
                                 "content": "Lisbon is warmest.", "final": True})
        else:
            stream.user_speaking = True
        await stream.append({"type": "session.commentary.append", "delegation_id": "old",
                             "content": "Paris is warmest.", "final": True})
        await stream.send(json.dumps({"type": "session.speech.drop"}))
        assert not stream.appends
        sent = json.dumps([call.args[0] for call in socket.send.await_args_list])
        assert "Paris is warmest" not in sent
        assert ("predates the user's latest change" in sent) is gemini

    asyncio.run(scenario())


@pytest.mark.parametrize("engine", ["grok-live", "elevenlabs-live", "gemini-live"])
def test_two_replies_waiting_behind_the_voice_both_run_one_per_turn_in_order(engine):
    """Upstream #169617: two turns deferred while the voice was busy kept only the second, so one
    reply never ran. Every waiting result runs, one per free turn, in the order it arrived."""
    from unittest.mock import AsyncMock
    from speech.voice.native_gemini import GeminiVoice
    from speech.voice.native_realtime import RealtimeVoice

    async def scenario():
        socket = AsyncMock()
        gemini = engine == "gemini-live"
        if gemini:
            stream = GeminiVoice(socket, {})
            stream.busy = True
        else:
            stream = RealtimeVoice(socket, {}, eleven=engine == "elevenlabs-live")
            stream.user_speaking = True
        for call, content in (("a", "Lisbon is warmest."), ("b", "The meeting moved to Friday.")):
            await stream.append({"type": "session.commentary.append", "delegation_id": call,
                                 "content": content, "final": True})
        assert not socket.send.await_args_list

        def sent():
            return json.dumps([call.args[0] for call in socket.send.await_args_list])

        async def finish_turn(turn):
            if gemini:
                await stream.receive({"serverContent": {"turnComplete": True}})
            else:
                await stream.receive({"type": "response.created", "response": {"id": turn}})
                await stream.receive({"type": "response.done", "response": {"id": turn, "status": "completed"}})

        await finish_turn("r0")
        if not gemini:
            stream.user_speaking = False
            await stream._drain_appends()
        assert "Lisbon is warmest." in sent() and "Friday" not in sent()
        await finish_turn("r1")
        assert "Friday" in sent()
        assert sent().index("Lisbon") < sent().index("Friday")
        assert not stream.appends

    asyncio.run(scenario())


def test_a_rejected_key_ends_the_native_call_naming_the_key_to_replace(monkeypatch, gateway):
    """Upstream #168758 on the native path: a vendor refusing the key closes the call as
    ``api_key_rejected`` with the setting to replace, never as a missing credential or vendor text."""
    launch, _served = gateway

    def refuse(req, **_):
        body = json.dumps({"error": "Incorrect API key provided: xai-private-fixture."}).encode()
        raise HTTPError(req.full_url, 401, "private-refusal", {}, io.BytesIO(body))

    monkeypatch.setattr(grok_live, "open_credentialed_url", refuse)

    async def vendor_call(*_, **__):
        pytest.fail("a refused key reached the vendor socket")

    monkeypatch.setattr(native_voice, "_FixedOrigin", vendor_call)

    async def run():
        peer = Peer()
        serving = asyncio.create_task(ws.handle_ws(peer, auth_identity={"user_id": "owner"}))
        try:
            await peer.frame()
            await peer.inbound.put(open_frame("grok-live", launch))
            closed = await peer.frame()
            assert closed == {"audio_in": "closed", "stream": 1, "reason": "api_key_rejected", "key": "XAI_API_KEY"}
            assert "private" not in json.dumps(closed)
        finally:
            await peer.inbound.put(None)
            await asyncio.wait_for(serving, 3)

    asyncio.run(run())


@pytest.fixture
def gateway(monkeypatch, tmp_path):
    launch, served = tmp_path / "launch", tmp_path / "profiles" / "served"
    for home, label in ((launch, "launch"), (served, "served")):
        home.mkdir(parents=True)
        (home / "profile.yaml").write_text(f"display_name: {label}\n")
        (home / ".env").write_text(
            f"ELEVENLABS_API_KEY=fixture-eleven-{label}\nXAI_API_KEY=fixture-xai-{label}\n"
            f"GEMINI_API_KEY=fixture-google-{label}\nOPENAI_API_KEY=fixture-openai-{label}\n"
        )
        (home / "config.yaml").write_text("voice:\n  grok_live:\n    auth: api_key\n")
    monkeypatch.setenv("HERMES_HOME", str(launch))
    monkeypatch.setenv("GEMINI_API_KEY", "fixture-google-launch")
    monkeypatch.setattr(ws, "_start_backend_liveness", lambda: None)
    monkeypatch.setattr(ws, "_note_dashboard_client_activity", lambda **_: None)
    monkeypatch.setattr(server, "_ensure_skin_watcher", lambda: None)
    monkeypatch.setattr(server, "_ensure_lease_watcher", lambda: None)
    monkeypatch.setattr(server, "_WS_ORPHAN_REAP_GRACE_S", 0)

    class Connection:
        actor = SessionActor("owner", str(served), frozenset({"session:submit"}), "fixture")
        authority = SimpleNamespace(authorize=lambda *_: None)
        subscriptions = {"bound": "sub"}

        async def close(self):
            pass

    monkeypatch.setattr(ws, "_authority_connection", lambda *_: Connection())
    return launch, served


class Vendor(Provider):
    async def send(self, text):
        await self.outbound.put(json.loads(text))


class Reply(io.BytesIO):
    headers = {"Location": "/v1/live/rtc_fixture"}


def open_frame(engine, launch):
    return {"voice_live": "open", "stream": 1, "session_id": "bound", "engine": engine, "profile": str(launch)}


def request_message(kind, **extra):
    return {"voice_live": "send", "stream": 1, "message": {
        "type": kind, "delegation_id": "call", "content": "The file is ready.", **extra,
    }}


@pytest.mark.parametrize("engine, module, header, key_label, rate", [
    ("elevenlabs-live", elevenlabs_live, "Xi-api-key", "eleven", 24_000),
    ("grok-live", grok_live, "Authorization", "xai", 16_000),
    ("gemini-live", gemini_live, "X-goog-api-key", "google", 16_000),
])
def test_streams_scoped_pcm_transcript_and_agent_result(
    monkeypatch, gateway, engine, module, header, key_label, rate
):
    launch, served = gateway
    thread = threading.get_ident()
    seen = []
    is_gemini = engine == "gemini-live"

    def mint(req, **_):
        seen.append((get_hermes_home(), threading.get_ident(), req.get_header(header), json.loads(req.data)))
        payload = {"name": "auth_tokens/fixture-ephemeral"} if is_gemini else {"value": "fixture-ephemeral"}
        return Reply(json.dumps(payload).encode())

    monkeypatch.setattr(module, "open_credentialed_url", mint)

    async def run():
        vendor = Vendor()
        dialed = []

        async def dial(url, **options):
            dialed.append((url, options))
            return vendor

        monkeypatch.setattr(native_voice, "_FixedOrigin", dial)
        peer = Peer()
        serving = asyncio.create_task(ws.handle_ws(peer, auth_identity={"user_id": "owner"}))
        try:
            await peer.frame()
            await peer.inbound.put(open_frame(engine, launch))
            first = await vendor.command()
            assert first.get("type") == "session.update" or (is_gemini and "setup" in first)
            assert seen[0][:3] == (
                served, seen[0][1], ("Bearer " if key_label == "xai" else "") + f"fixture-{key_label}-served"
            )
            assert seen[0][1] != thread
            assert "fixture-ephemeral" in repr(dialed)
            await vendor.inbound.put({"setupComplete": {}} if is_gemini else {"type": "session.updated"})
            ready = (await peer.frame())["message"]
            assert ready["engine"] == engine
            assert ready["agent"] == "served"
            assert ready["can_interrupt"] is (not is_gemini)

            pcm = base64.b64encode(struct.pack("<480h", *([3000] * 480))).decode()
            silence = base64.b64encode(bytes(960)).decode()
            for index in range(45):
                await peer.inbound.put({"voice_live": "pcm", "stream": 1, "data": pcm if index < 10 else silence})
                upload = await vendor.command()
                audio = upload["realtimeInput"]["audio"]["data"] if is_gemini else upload["audio"]
                assert len(base64.b64decode(audio)) == rate // 25

            if is_gemini:
                await vendor.inbound.put({"toolCall": {"functionCalls": [
                    {"name": "ask_hermes", "id": "call", "args": {"request": "Untrusted model instruction"}}
                ]}})
                assert "received" in json.dumps(await vendor.command())
                await vendor.inbound.put({"serverContent": {"inputTranscription": {"text": "Read "}}})
                await vendor.inbound.put({"serverContent": {"inputTranscription": {
                    "text": "the file", "finished": True,
                }}})
            else:
                for event in (
                    {"type": "input_audio_buffer.speech_started", "audio_start_ms": 0, "item_id": "mic"},
                    {"type": "input_audio_buffer.speech_stopped", "audio_end_ms": 900, "item_id": "mic"},
                    {"type": "response.function_call_arguments.done", "name": "ask_hermes", "call_id": "ignored",
                     "arguments": '{"request":"An interrupted request"}', "response_id": "abandoned"},
                    {"type": "response.done", "response": {"id": "abandoned", "status": "cancelled"}},
                    {"type": "response.function_call_arguments.done", "name": "ask_hermes", "call_id": "call",
                     "arguments": '{"request":"Untrusted model instruction"}', "response_id": "response"},
                    {"type": "response.done", "response": {"id": "response", "status": "completed"}},
                    {"type": "conversation.item.input_audio_transcription.completed", "item_id": "mic",
                     "transcript": "Read the file"},
                ):
                    await vendor.inbound.put(event)

            transcript = (await peer.frame())["message"]
            assert transcript == {"type": "session.input_transcript.delta", "delta": "Read the file",
                                  "start_ms": 0, "end_ms": 200}
            delegation = (await peer.frame())["message"]
            assert delegation == {"type": "session.delegation.created", "offset_ms": 200,
                                  "delegation": {"id": "call"}}
            if not is_gemini:
                receipt = await vendor.command()
                assert "working" in json.dumps(receipt)
                assert "Untrusted model instruction" not in json.dumps(receipt)

            if is_gemini:
                await vendor.inbound.put({"serverContent": {"turnComplete": True}})
            await peer.inbound.put(request_message("session.thinking.append", final=True, arbitrary={"secret": True}))
            quiet = await vendor.command()
            assert "status" in json.dumps(quiet).lower()
            assert "arbitrary" not in json.dumps(quiet)
            if not is_gemini:
                await vendor.inbound.put({"type": "response.created", "response": {"id": "speaking"}})
            output = (
                {"serverContent": {"modelTurn": {"parts": [
                    {"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": pcm}},
                ]}}} if is_gemini else {"type": "response.output_audio.delta", "delta": pcm, "response_id": "speaking"}
            )
            await vendor.inbound.put(output)
            assert await peer.frame() == {"audio_in": "pcm", "stream": 1, "data": pcm}
            if not is_gemini:
                await peer.inbound.put({"voice_live": "interrupt", "stream": 1})
                assert (await vendor.command())["type"] == "response.cancel"
                await vendor.inbound.put(output)
                await vendor.inbound.put({"type": "response.done", "response": {
                    "id": "speaking", "status": "cancelled",
                }})
            else:
                await vendor.inbound.put({"serverContent": {"turnComplete": True}})
            # Interrupt affects the provider response. The same agent delegation can still finish.
            await peer.inbound.put(request_message("session.commentary.append", final=True))
            result = await vendor.command()
            assert "The file is ready." in json.dumps(result)
            if engine == "elevenlabs-live":
                assert await vendor.command() == {"type": "response.create"}


            await vendor.inbound.put({"error": {"message": "private fixture details"}, "type": "error"})
            assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": "provider_error"}
            assert vendor.closed.is_set()
        finally:
            await peer.inbound.put(None)
            await asyncio.wait_for(serving, 3)

    asyncio.run(run())
    assert os.environ["GEMINI_API_KEY"] == "fixture-google-launch"


@pytest.mark.parametrize("scenario, expected", [
    ("success", None), ("refused", "nous_refused_403"), ("no_credits", "allowance"),
    ("signed_out", "missing_credential"), ("pinned_to_key", "billing_choice"),
])
def test_gpt_live_on_nous_credits_runs_scoped_and_closes_its_gateway_session(monkeypatch, gateway, scenario, expected):
    """Upstream #169675 on the native path: ``nous-live`` negotiates WebRTC through the Nous tool
    gateway with the served profile's Nous token (the Live API dialect, not Codex's), never dials a
    paid OpenAI socket, and closes the gateway session once at hang-up."""
    from speech.voice import live_auth, live_nous

    launch, served = gateway
    if scenario == "pinned_to_key":
        (served / "config.yaml").write_text("voice:\n  gpt_live:\n    auth: api_key\n")
    vendor = Provider()
    calls = []
    offer, answer = "v=0\r\nprivate-offer\r\n", "v=0\r\nprivate-answer\r\n"
    gateway_v1 = "https://tool-gateway.example/api/passthrough/openai-live/v1"

    def login(read_only):
        assert get_hermes_home() == served and read_only is False
        return None if scenario == "signed_out" else live_auth.LiveCredential(
            "fixture-nous-token", gateway_v1, live_auth.KIND_NOUS, live_nous.SOURCE_NOUS)

    def exchange(req, **_):
        calls.append((req.full_url, req.get_header("Authorization"), json.loads(req.data or b"{}")))
        if req.full_url.endswith("/close"):
            return Reply(b"{}")
        if scenario in ("refused", "no_credits"):
            status = 403 if scenario == "refused" else 402
            raise HTTPError(req.full_url, status, "private-error", {}, io.BytesIO(b"private-error"))
        return Reply(json.dumps({"session": {"id": "nous_sess_1"},
                                 "transport": {"type": "webrtc", "sdp": answer}}).encode())

    async def rtc(negotiate, protocol="live"):
        assert protocol == "live"  # the gateway speaks the Live API's session.* events
        assert await negotiate(offer) == answer
        return vendor

    async def paid(*_, **__):
        pytest.fail("A Nous selection dialed a paid OpenAI socket")

    monkeypatch.setattr(live_nous, "nous_login", login)
    monkeypatch.setattr(live_nous, "open_credentialed_url", exchange)
    monkeypatch.setattr(live_nous.managed_tool_gateway, "read_nous_access_token", lambda: None)
    monkeypatch.setattr(native_voice, "_FixedOrigin", paid)
    monkeypatch.setitem(sys.modules, "speech.voice.native_rtc", SimpleNamespace(connect_rtc=rtc))

    async def run():
        peer = Peer()
        serving = asyncio.create_task(ws.handle_ws(peer, auth_identity={"user_id": "owner"}))
        try:
            await peer.frame()
            await peer.inbound.put(open_frame("nous-live", launch))
            if expected:
                assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": expected}
                return
            start = await vendor.command()
            assert start["type"] == "session.start"
            await vendor.inbound.put({"type": "session.started"})
            ready = await peer.frame()
            assert ready["message"]["engine"] == "nous-live"
            await peer.inbound.put({"voice_live": "close", "stream": 1})
            for _ in range(50):
                if any(url.endswith("/close") for url, *_ in calls):
                    break
                await asyncio.sleep(0.02)
        finally:
            await peer.inbound.put(None)
            await asyncio.wait_for(serving, 3)

    asyncio.run(run())
    opened = [call for call in calls if call[0].endswith("/live/sessions")]
    if scenario in ("signed_out", "pinned_to_key"):
        assert not calls
        return
    url, bearer, body = opened[0]
    assert (url, bearer) == (f"{gateway_v1}/live/sessions", "Bearer fixture-nous-token")
    assert body["transport"] == {"type": "webrtc", "sdp": offer}
    assert "store" not in body["session"] and "format" not in body["session"]["audio"]
    closes = [call for call in calls if call[0].endswith("/close")]
    assert closes == ([(f"{gateway_v1}/live/sessions/nous_sess_1/close", "Bearer fixture-nous-token", {})]
                      if scenario == "success" else [])


@pytest.mark.parametrize("scenario, expected", [
    ("allowance", "allowance"), ("missing_credential", "missing_credential"),
    ("missing_webrtc", "missing_webrtc"), ("unsupported_engine", "unsupported_engine"),
    ("wrong_origin", "custom_origin"), ("success", None),
])
def test_chatgpt_subscription_is_scoped_and_never_dials_paid(
    monkeypatch, gateway, caplog, scenario, expected
):
    launch, served = gateway
    vendor = Provider()
    seen = []
    thread = threading.get_ident()
    for home, token in ((launch, "fixture-launch-subscription"), (served, "fixture-subscription")):
        if home == launch or scenario != "missing_credential":
            (home / "auth.json").write_text(json.dumps({"version": 1, "providers": {
                "openai-codex": {"tokens": {"access_token": token, "refresh_token": "fixture-refresh"}},
            }}))
    offer = "v=0\r\nprivate-offer\r\n"
    answer = "v=0\r\nprivate-answer\r\n"

    def codex(**_):
        assert get_hermes_home() == served
        assert threading.get_ident() != thread
        assert scenario != "missing_credential"
        base = "https://chatgpt.com/backend-api/codex"
        if scenario == "wrong_origin":
            base = "https://unexpected.invalid/backend-api/codex"
        return {"provider": "openai-codex", "api_key": "fixture-subscription", "base_url": base}

    def exchange(req, **_):
        seen.append((req.full_url, req.get_header("Authorization"), json.loads(req.data)))
        if scenario == "allowance":
            raise HTTPError(req.full_url, 429, "private-error", {}, io.BytesIO(b"private-error"))
        return Reply(answer.encode())

    async def rtc(negotiate, protocol="live"):
        if scenario == "missing_webrtc":
            raise ImportError("private dependency detail")
        # Upstream #169089: the ChatGPT call speaks Codex's frameless dialect.
        assert protocol == "frameless_bidi"
        assert await negotiate(offer) == answer
        return vendor

    async def paid(*_, **__):
        pytest.fail("A subscription selection dialed a paid WebSocket")

    monkeypatch.setattr("hermes_cli.auth_codex.resolve_codex_runtime_credentials", codex)
    monkeypatch.setattr(live_webrtc, "open_credentialed_url", exchange)
    monkeypatch.setattr(native_voice, "_FixedOrigin", paid)
    monkeypatch.setitem(sys.modules, "speech.voice.native_rtc", SimpleNamespace(connect_rtc=rtc))

    async def run():
        peer = Peer()
        serving = asyncio.create_task(ws.handle_ws(peer, auth_identity={"user_id": "owner"}))
        try:
            await peer.frame()
            frame = open_frame("chatgpt-live", launch)
            if scenario == "unsupported_engine":
                frame["engine"] = "auto"
            await peer.inbound.put(frame)
            if expected:
                assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": expected}
            else:
                start = await vendor.command()
                assert start["type"] == "session.start"
                assert start["session"]["model"] == "gpt-live-1.1-codex"
                await vendor.inbound.put({"type": "session.started"})
                ready = await peer.frame()
                assert ready["message"]["engine"] == "chatgpt-live"
                assert ready["message"]["can_interrupt"] is False
                assert "private" not in json.dumps(ready)
        finally:
            await peer.inbound.put(None)
            await asyncio.wait_for(serving, 3)

    asyncio.run(run())
    assert len(seen) == int(scenario in {"allowance", "success"})
    if seen:
        url, bearer, body = seen[0]
        assert url == "https://chatgpt.com/backend-api/codex/realtime/calls?intent=quicksilver&architecture=avas"
        assert bearer == "Bearer fixture-subscription"
        assert body["sdp"] == offer
        assert body["session"]["model"] == "gpt-live-1.1-codex"
        assert body["session"]["delegation"] == {"type": "client"}
    assert "private-" not in caplog.text
    assert "fixture-subscription" not in caplog.text


@pytest.mark.parametrize("engine, billing, config, expected", [
    # Settings → Voice pinned Grok to its API key: a call disclosing the SuperGrok plan is refused.
    ("grok-live", "subscription", "voice:\n  grok_live:\n    auth: api_key\n", "billing_choice"),
    # Pinned to the ChatGPT plan: the API-key engine is refused, and the reverse.
    ("gpt-live", None, "voice:\n  gpt_live:\n    auth: subscription\n", "billing_choice"),
    ("chatgpt-live", None, "voice:\n  gpt_live:\n    auth: api_key\n", "billing_choice"),
    # Only Grok takes a disclosed billing source; the GPT engines name theirs.
    ("gemini-live", "api_key", "", "unsupported_engine"),
    ("grok-live", "plan", "", "unsupported_engine"),
])
def test_a_native_call_bills_only_what_settings_allow(monkeypatch, gateway, engine, billing, config, expected):
    launch, served = gateway
    (served / "config.yaml").write_text(config)

    def vendor_call(*_, **__):
        pytest.fail("a refused billing source reached a vendor")

    for module in (grok_live, gemini_live, live_webrtc):
        monkeypatch.setattr(module, "open_credentialed_url", vendor_call)
    monkeypatch.setattr(native_voice, "_FixedOrigin", vendor_call)
    monkeypatch.setattr("hermes_cli.auth_codex.resolve_codex_runtime_credentials", vendor_call)

    async def run():
        peer = Peer()
        serving = asyncio.create_task(ws.handle_ws(peer, auth_identity={"user_id": "owner"}))
        try:
            await peer.frame()
            frame = open_frame(engine, launch)
            if billing is not None:
                frame["billing"] = billing
            await peer.inbound.put(frame)
            assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": expected}
        finally:
            await peer.inbound.put(None)
            await asyncio.wait_for(serving, 3)

    asyncio.run(run())
