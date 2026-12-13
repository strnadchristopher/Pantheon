"""Drive the canonical websocket with a fake OpenAI peer and two real profile homes."""
import asyncio
import base64
import json
import os
from types import SimpleNamespace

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
            assert ready == {"type": "session.started", "agent": "Served bot", "projects": ["Scoped project"]}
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
            await peer.inbound.put({"voice_live": "send", "stream": 2, "message": commentary})
            assert await provider.command() == commentary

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
