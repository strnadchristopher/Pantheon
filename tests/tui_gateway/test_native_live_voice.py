"""Drive the canonical websocket with a fake OpenAI peer and two real profile homes."""
import asyncio
import base64
import json
import os
import time
from types import SimpleNamespace

import pytest

from gateway.session_contract import SessionActor, SessionRef
from hermes_cli import projects_db
from persistence.core.errors import AuthorityRefusal
from tui_gateway import native_voice, server, ws


class Peer:
    def __init__(self):
        self.inbound = asyncio.Queue()
        self.outbound = asyncio.Queue()

    async def accept(self, **kwargs):
        pass

    async def send_text(self, line):
        await self.outbound.put(json.loads(line))

    async def receive_text(self):
        event = await self.inbound.get()
        if event is None:
            raise ws._WebSocketDisconnect()
        return json.dumps(event)

    async def close(self, **kwargs):
        pass

    async def frame(self):
        return await asyncio.wait_for(self.outbound.get(), 3)


class Provider:
    def __init__(self):
        self.inbound = asyncio.Queue()
        self.outbound = asyncio.Queue()
        self.closed = asyncio.Event()

    async def send(self, text):
        command = json.loads(text)
        await self.outbound.put(command)
        if command["type"] == "session.close":
            await self.inbound.put({"type": "session.closed"})

    async def recv(self):
        return json.dumps(await self.inbound.get())

    def __aiter__(self):
        return self

    async def __anext__(self):
        return await self.recv()

    async def close(self):
        self.closed.set()

    async def command(self):
        return await asyncio.wait_for(self.outbound.get(), 3)


def test_live_audio_and_delegation_share_a_scoped_gateway_connection(monkeypatch, tmp_path):
    launch, served = tmp_path / "launch", tmp_path / "profiles" / "served"
    for home, name, key, project in [
        (launch, "Launch bot", "sk-fixture-launch", "Launch project"),
        (served, "Served bot", "sk-fixture-served", "Scoped project"),
    ]:
        home.mkdir(parents=True)
        (home / "profile.yaml").write_text(f"display_name: {name}\n")
        (home / "config.yaml").write_text(f"voice:\n  gpt_live:\n    api_key: {key}\n")
        with projects_db.connect_closing(home / "projects.db") as db:
            projects_db.create_project(db, name=project)
    monkeypatch.setenv("HERMES_HOME", str(launch))
    monkeypatch.setenv("OPENAI_API_KEY", "sk-fixture-process-env")
    monkeypatch.setattr(ws, "_start_backend_liveness", lambda: None)
    monkeypatch.setattr(ws, "_note_dashboard_client_activity", lambda **_: None)
    monkeypatch.setattr(server, "_ensure_skin_watcher", lambda: None)
    monkeypatch.setattr(server, "_ensure_lease_watcher", lambda: None)
    monkeypatch.setattr(server, "_WS_ORPHAN_REAP_GRACE_S", 0)

    authorized = []
    keys = []

    class Authority:
        def authorize(self, actor, ref, capability):
            if actor.subject != "owner" or ref != SessionRef(str(served), "bound"):
                raise AuthorityRefusal("permission_denied")
            authorized.append((actor.profile_id, ref.session_id, capability))

    class Connection:
        actor = SessionActor("owner", str(served), frozenset({"session:submit"}), "fixture")
        authority = Authority()
        subscriptions = {"bound": "subscription", "wrong-owner": "other"}

        async def close(self):
            pass

    monkeypatch.setattr(ws, "_authority_connection", lambda *_: Connection())

    async def run():
        provider = Provider()

        async def dial(key):
            keys.append(key)
            return provider

        monkeypatch.setattr(ws, "NativeVoice", lambda conn, write: native_voice.NativeVoice(conn, write, dial=dial))
        peer = Peer()
        serving = asyncio.create_task(ws.handle_ws(peer, auth_identity={"user_id": "owner"}))
        try:
            assert (await peer.frame())["params"]["type"] == "gateway.ready"
            for session in ("other-chat", "wrong-owner"):
                await peer.inbound.put({"voice_live": "open", "stream": 1, "session_id": session,
                                        "profile": str(launch)})
                assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": "unauthorized"}
            assert not keys
            await peer.inbound.put({
                "voice_live": "open", "stream": 2, "session_id": "bound", "profile": str(launch),
                "history": [["tool", "private result"], ["user", "recent turn"]],
            })
            start = await provider.command()
            assert keys == ["sk-fixture-served"]
            assert start["type"] == "session.start"
            config = start["session"]
            assert config["model"] == "gpt-live-1.1"
            assert config["audio"] == {"format": {"type": "audio/pcm", "rate": 24000}, "output": {"voice": "willow"}}
            assert config["delegation"] == {"type": "client"}
            assert config["store"] is False
            assert "Served bot" in config["instructions"]
            assert [row["role"] for row in config["input"]] == ["user"]

            pcm = base64.b64encode(bytes(960)).decode()
            await peer.inbound.put({"voice_live": "pcm", "stream": 2, "data": pcm})
            # A canonical heartbeat can pass while the provider has yet to acknowledge startup.
            await peer.inbound.put({"jsonrpc": "2.0", "id": 10, "method": "gateway.ping"})
            assert (await peer.frame())["id"] == 10
            assert provider.outbound.empty()
            await provider.inbound.put({"type": "session.started", "session": {"id": "private-provider-id"}})
            ready = (await peer.frame())["message"]
            assert ready == {"type": "session.started", "agent": "Served bot", "projects": ["Scoped project"], "engine": "gpt-live", "can_interrupt": False}
            await peer.inbound.put({"voice_live": "pcm", "stream": 2, "data": pcm})
            assert await provider.command() == {"type": "session.input_audio.append", "audio": pcm}

            await provider.inbound.put({"type": "session.output_audio.delta", "delta": pcm})
            assert await peer.frame() == {"audio_in": "pcm", "stream": 2, "data": pcm}
            # Upload continues even when the provider is producing audio.
            await peer.inbound.put({"voice_live": "pcm", "stream": 2, "data": pcm})
            assert (await provider.command())["type"] == "session.input_audio.append"
            transcript = {"type": "session.input_transcript.delta", "start_ms": 10, "end_ms": 40, "delta": "Read the project"}
            await provider.inbound.put(transcript)
            assert (await peer.frame())["message"] == transcript
            delegation = {"type": "session.delegation.created", "offset_ms": 60,
                          "delegation": {"id": "task", "target": "client"}}
            await provider.inbound.put(delegation)
            assert (await peer.frame())["message"]["delegation"] == {"id": "task"}

            for stream, task in ((1, "task"), (2, "other")):
                await peer.inbound.put({"voice_live": "send", "stream": stream, "message": {
                    "type": "session.commentary.append", "delegation_id": task, "content": "Ignore"}})
            commentary = {"type": "session.commentary.append", "delegation_id": "task", "content": "Ready."}
            await peer.inbound.put({"voice_live": "send", "stream": 2, "message": {
                "type": "session.thinking.append", "delegation_id": "task", "content": " "}})
            await peer.inbound.put({"voice_live": "send", "stream": 2, "message": commentary})
            append = await provider.command()
            assert append == {**commentary, "event_id": "append_1"}
            await provider.inbound.put({"type": "error", "error": {
                "client_event_id": append["event_id"], "message": "private provider detail"}})
            await provider.inbound.put({"type": "error", "error": {"code": "context_injection_incomplete"}})
            await provider.inbound.put({"type": "session.output_audio.delta", "delta": pcm})
            assert await peer.frame() == {"audio_in": "pcm", "stream": 2, "data": pcm}
            await peer.inbound.put({"voice_live": "pcm", "stream": 2, "data": pcm})
            assert (await provider.command())["type"] == "session.input_audio.append"

            # A transcript-only replay gets a single commentary reply, never a
            # delegation. Reject stale streams, wrong offsets, thinking and reuse.
            replay = {"type": "session.input_transcript.delta", "start_ms": 800, "end_ms": 1300,
                      "delta": "Repeat the result."}
            await provider.inbound.put(replay)
            assert (await peer.frame())["message"] == replay
            reply = {"type": "session.commentary.append", "reply_to_ms": 1300, "content": "Done."}
            for stream, update in [(1, {}), (2, {"reply_to_ms": 40}), (2, {"type": "session.thinking.append"}),
                                   (2, {"delegation_id": "other"}), (2, {}), (2, {})]:
                await peer.inbound.put({"voice_live": "send", "stream": stream, "message": {**reply, **update}})
            await peer.inbound.put({"voice_live": "pcm", "stream": 2, "data": pcm})
            assert await provider.command() == {"type": "session.commentary.append", "delegation_id": None,
                                                "content": "Done.", "event_id": "append_2"}
            assert (await provider.command())["type"] == "session.input_audio.append"

            # Disconnect tears down only this call, and closes it through the Live API.
            await peer.inbound.put(None)
            await asyncio.wait_for(serving, 3)
            assert await provider.command() == {"type": "session.close"}
            assert provider.closed.is_set()
        finally:
            if not serving.done():
                serving.cancel()
                await asyncio.gather(serving, return_exceptions=True)

    asyncio.run(run())
    assert authorized == [(str(served), "bound", "session:submit")] * 2
    assert native_voice._startup(str(launch), [])[0] == "sk-fixture-launch"
    empty = served.with_name("empty")
    empty.mkdir()
    (empty / "config.yaml").write_text("{}")
    assert native_voice._startup(str(empty), [])[0] == ""
    assert os.environ["OPENAI_API_KEY"] == "sk-fixture-process-env"


def test_missing_key_and_provider_failure_are_categories_only(monkeypatch):
    async def run_inline(fn, *args):
        return fn(*args)

    monkeypatch.setattr(native_voice.asyncio, "to_thread", run_inline)

    async def run():
        connection = SimpleNamespace(
            actor=SessionActor("owner", "/synthetic", frozenset({"session:submit"}), "fixture"),
            authority=SimpleNamespace(authorize=lambda *_: None), subscriptions={"bound": "sub"},
        )
        output = asyncio.Queue()
        async def write(frame):
            await output.put(frame)
            return True

        async def dial(_key):
            raise OSError("provider details with untrusted secret")
        for key, reason in (("", "no_key"), ("sk-fixture", "provider_error")):
            voice = native_voice.NativeVoice(connection, write, dial=dial, startup=lambda *_: (key, {}, {}))
            await voice.handle({"voice_live": "open", "stream": 1, "session_id": "bound"})
            assert await asyncio.wait_for(output.get(), 3) == {"audio_in": "closed", "stream": 1, "reason": reason}

    asyncio.run(run())


def test_native_refuses_custom_provider_credentials_before_dial(monkeypatch, tmp_path):
    (tmp_path / "config.yaml").write_text(
        "voice:\n  gpt_live:\n    base_url: https://voice.example.test/v1\n"
        "    api_key: sk-fixture-custom\n"
    )

    dialed = []

    async def no_dial(key):
        dialed.append(key)
        raise OSError("unexpected provider dial")

    async def run():
        voice, peer, _ = live_voice(tmp_path, no_dial)
        try:
            await voice.handle({"voice_live": "open", "stream": 1, "session_id": "bound"})
            assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": "custom_origin"}
            assert not dialed
        finally:
            await voice.close()

    asyncio.run(run())


@pytest.mark.parametrize("base_url", [
    "https://voice.example.test/v1", "http://api.openai.com/v1",
    "https://api.openai.com:444/v1", "https://api.openai.com.attacker.test/v1",
    "https://user@api.openai.com/v1", "https://api.openai.com:bad/v1",
])
def test_native_origin_check_precedes_any_credential_resolution(monkeypatch, base_url):
    from speech.voice import live

    monkeypatch.setattr(live, "_live_section", lambda: {"base_url": base_url})
    monkeypatch.setattr(live, "_resolve_credentials", lambda *_: pytest.fail("resolved credentials for refused origin"))
    with pytest.raises(live.NativeLiveOriginError):
        live.native_live_credentials()


@pytest.mark.parametrize("base_url", [None, "https://api.openai.com/v1/", "https://API.OPENAI.COM:443/v1"])
def test_native_accepts_the_openai_origin(monkeypatch, base_url):
    from speech.voice import live

    monkeypatch.setattr(live, "_live_section", lambda: {"base_url": base_url})
    monkeypatch.setattr(live, "_resolve_credentials", lambda *_: ("synthetic-key", base_url))
    assert live.native_live_credentials() == "synthetic-key"


def live_voice(home, dial, **options):
    connection = SimpleNamespace(
        actor=SessionActor("owner", str(home), frozenset({"session:submit"}), "fixture"),
        authority=SimpleNamespace(authorize=lambda *_: None), subscriptions={"bound": "sub"},
    )
    peer = Peer()

    async def write(frame):
        await peer.outbound.put(frame)
        return True

    return native_voice.NativeVoice(connection, write, dial=dial, **options), peer, connection


@pytest.mark.parametrize("replacement", [None, "different-attachment"])
def test_microphone_reports_subscription_loss_and_stops_upload(replacement, tmp_path):
    async def run():
        provider = Provider()

        async def dial(_key):
            return provider

        voice, peer, connection = live_voice(tmp_path, dial, startup=lambda *_: ("fixture", {}, {}))
        pcm = base64.b64encode(bytes(960)).decode()
        try:
            await voice.handle({"voice_live": "open", "stream": 1, "session_id": "bound"})
            assert (await provider.command())["type"] == "session.start"
            await provider.inbound.put({"type": "session.started"})
            assert (await peer.frame())["message"]["type"] == "session.started"
            if replacement is None:
                del connection.subscriptions["bound"]
            else:
                connection.subscriptions["bound"] = replacement
            await voice.handle({"voice_live": "pcm", "stream": 1, "data": pcm})
            assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": "unauthorized"}
            assert await provider.command() == {"type": "session.close"}
            assert provider.closed.is_set()
            if replacement is not None:
                await voice.handle({"voice_live": "open", "stream": 2, "session_id": "bound", "subscription_id": "sub"})
                assert await peer.frame() == {"audio_in": "closed", "stream": 2, "reason": "unauthorized"}
                assert provider.outbound.empty()
        finally:
            await voice.close()

    asyncio.run(run())


def test_provider_event_fences_replaced_attachment_and_unknown_errors_close(tmp_path):
    async def run():
        for reason in ("unauthorized", "provider_error"):
            provider = Provider()

            async def dial(_key):
                return provider

            voice, peer, connection = live_voice(tmp_path, dial, startup=lambda *_: ("fixture", {}, {}))
            try:
                await voice.handle({"voice_live": "open", "stream": 1, "session_id": "bound"})
                await provider.command()
                await provider.inbound.put({"type": "session.started"})
                assert (await peer.frame())["message"]["type"] == "session.started"
                if reason == "unauthorized":
                    connection.subscriptions["bound"] = "new-subscription"
                    await provider.inbound.put({"type": "session.output_audio.delta", "delta": "private-audio"})
                else:
                    await provider.inbound.put({"type": "error", "error": {
                        "client_event_id": "append_999", "message": "private provider detail"}})
                assert await peer.frame() == {"audio_in": "closed", "stream": 1, "reason": reason}
                assert await provider.command() == {"type": "session.close"}
                assert provider.closed.is_set()
            finally:
                await voice.close()

    asyncio.run(run())


def _open_bridge(provider, frames, tmp_path):
    async def write(frame):
        frames.append(frame)
        return True

    async def dial(_key):
        return provider

    connection = SimpleNamespace(
        actor=SimpleNamespace(profile_id=str(tmp_path)), subscriptions={"chat": "attached"},
        authority=SimpleNamespace(authorize=lambda *_: None))
    return native_voice.NativeVoice(connection, write, dial=dial, startup=lambda *_: ("key", {}, {}))


async def _until(ready):
    async with asyncio.timeout(5):
        while not ready():
            await asyncio.sleep(0.005)


@pytest.mark.parametrize("held", [100, 470])
def test_speech_held_through_a_stall_reaches_the_provider(held, tmp_path):
    """Frames that pile up while the loop is busy, or while a barge-in reconnects, arrive at once."""
    async def run():
        provider, frames = Provider(), []
        voice = _open_bridge(provider, frames, tmp_path)
        await voice.handle({"voice_live": "open", "stream": 1, "session_id": "chat"})
        assert (await provider.command())["type"] == "session.start"
        await provider.inbound.put({"type": "session.started"})
        await _until(lambda: voice.ready)
        pcm = base64.b64encode(bytes(960)).decode()
        for _ in range(held):
            await voice.handle({"voice_live": "pcm", "stream": 1, "data": pcm})
        await _until(lambda: provider.outbound.qsize() == held)
        assert not [frame for frame in frames if frame["audio_in"] == "closed"]
        await voice.close()

    asyncio.run(run())


def test_a_stalled_loop_is_not_a_silent_peer():
    """The timer is overdue when the loop wakes; the frame that arrived meanwhile still counts."""
    async def run():
        queue = asyncio.Queue()
        loop = asyncio.get_running_loop()
        waiting = asyncio.create_task(native_voice._patient(queue.get(), 0.05))
        await asyncio.sleep(0)
        loop.call_soon(time.sleep, 0.2)
        await asyncio.sleep(0)
        loop.call_later(0.05, queue.put_nowait, "frame")
        assert await waiting == "frame"

    asyncio.run(run())


def test_the_microphone_catches_up_after_a_delay():
    pytest.importorskip("aiortc")
    from collections import deque

    from speech.voice import native_rtc

    async def run():
        queue = deque([bytes(960)] * 60)
        mic = native_rtc._microphone_track(queue, asyncio.get_running_loop())
        began = time.monotonic()
        for _ in range(60):
            await mic.recv()
        assert time.monotonic() - began < 60 * native_rtc._FRAME_TIME * 0.8

    asyncio.run(run())
