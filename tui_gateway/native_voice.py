"""A single GPT-Live audio stream owned by an authenticated gateway connection."""
from __future__ import annotations

import asyncio
import base64
import json
import sqlite3
from contextlib import suppress
from pathlib import Path

from websockets.asyncio.client import connect
from websockets.exceptions import WebSocketException

from gateway.session_contract import SessionRef
from hermes_cli import projects_db
from hermes_cli.profiles import read_profile_meta
from hermes_constants import profile_name_for_home
from persistence.core.errors import AuthorityRefusal
from speech.voice.live import NATIVE_LIVE_URL, NativeLiveOriginError, native_live_config, native_live_credentials
from tui_gateway.launch_profile_policy import profile_config_scope

_PCM_FRAME = 960  # 20 ms, 24 kHz, mono PCM16LE
_APPEND_EVENTS = {"session.thinking.append", "session.commentary.append"}
_TRANSCRIPTS = {"session.input_transcript.delta", "session.output_transcript.delta"}


class _FixedOrigin(connect):
    def process_redirect(self, exc):
        return exc


async def _connect(key):
    return await _FixedOrigin(
        NATIVE_LIVE_URL, additional_headers={"Authorization": f"Bearer {key}"},
        proxy=None, open_timeout=8, close_timeout=1, max_size=128 * 1024, compression=None,
    )


async def _finish(socket):
    with suppress(TimeoutError, OSError, ValueError, WebSocketException):
        async with asyncio.timeout(0.75):
            await socket.send('{"type":"session.close"}')
            async for raw in socket:
                event = json.loads(raw)
                if isinstance(event, dict) and event.get("type") == "session.closed":
                    break


def _startup(home, recent):
    path = Path(home)
    with profile_config_scope(path):
        key = native_live_credentials()
        name = read_profile_meta(path).get("display_name") or profile_name_for_home(path)
    identity = name if name and name != "default" else "Hermes"
    projects = []
    db = path / "projects.db"
    if db.is_file():
        with suppress(sqlite3.Error), projects_db.connect_closing(db) as conn:
            rows = conn.execute("SELECT name FROM projects WHERE archived = 0 ORDER BY created_at LIMIT 12")
            projects = [" ".join(row["name"].split())[:100] for row in rows]
    return key, native_live_config(identity[:120], recent), {"agent": identity[:120], "projects": projects}


def _history(value):
    if not isinstance(value, list):
        return []
    return [
        (row[0], row[1][:750]) for row in value[-8:]
        if isinstance(row, list) and len(row) == 2 and row[0] in ("user", "assistant")
        and isinstance(row[1], str) and row[1].strip()
    ]


class NativeVoice:
    def __init__(self, connection, write, *, dial=_connect, startup=_startup):
        self.connection = connection
        self.write = write
        self.dial = dial
        self.startup = startup
        self.stream = None
        self.session_id = None
        self.subscription = None
        self.task = None
        self.queue = None
        self.socket = None
        self.ready = False
        self.delegations = set()
        self.append_sequence = 0

    def _authorize(self, session_id):
        connection = self.connection
        if connection is None or session_id not in connection.subscriptions:
            return False
        ref = SessionRef(connection.actor.profile_id, session_id)
        try:
            connection.authority.authorize(connection.actor, ref, "session:submit")
            return True
        except AuthorityRefusal:
            return False

    def _attached(self):
        return (self.subscription is not None
                and self.connection.subscriptions.get(self.session_id) == self.subscription)

    async def _emit(self, kind, stream, **fields):
        return await self.write({"audio_in": kind, "stream": stream, **fields})

    async def handle(self, frame):
        stream, op = frame.get("stream"), frame.get("voice_live")
        if type(stream) is not int or not 0 < stream < 2**64:
            return
        if op == "open":
            session_id = frame.get("session_id")
            if self.task is not None or not isinstance(session_id, str) or not self._authorize(session_id):
                await self._emit("closed", stream, reason="unauthorized")
                return
            self.stream, self.session_id = stream, session_id
            self.subscription = self.connection.subscriptions[session_id]
            if frame.get("subscription_id", self.subscription) != self.subscription:
                self._reset()
                await self._emit("closed", stream, reason="unauthorized")
                return
            self.queue = asyncio.Queue(50)
            self.task = asyncio.create_task(self._run(stream, _history(frame.get("history"))))
            return
        if stream != self.stream:
            return
        if op == "close":
            await self.close()
            return
        if not self._attached():
            await self.close()
            await self._emit("closed", stream, reason="unauthorized")
            return
        if not self.ready:
            return
        event = self._command(op, frame)
        if event is not None:
            try:
                self.queue.put_nowait(event)
            except asyncio.QueueFull:
                await self.close()
                await self._emit("closed", stream, reason="backlog")

    def _command(self, op, frame):
        if op == "pcm":
            audio = frame.get("data")
            if isinstance(audio, str) and len(audio) == 1280:
                with suppress(ValueError):
                    if len(base64.b64decode(audio, validate=True)) == _PCM_FRAME:
                        return {"type": "session.input_audio.append", "audio": audio}
        elif op == "send":
            message = frame.get("message")
            if not isinstance(message, dict):
                return None
            kind, task, content = (message.get(k) for k in ("type", "delegation_id", "content"))
            if isinstance(kind, str) and kind in _APPEND_EVENTS and isinstance(task, str) and task in self.delegations:
                if isinstance(content, str) and content.strip() and len(content.encode("utf-8", "replace")) <= 1200:
                    return {"type": kind, "delegation_id": task, "content": content}
        return None

    async def _send(self, socket):
        while True:
            try:
                command = await asyncio.wait_for(self.queue.get(), 8)
                if not self._attached():
                    return "unauthorized"
                if command["type"] in _APPEND_EVENTS:
                    self.append_sequence += 1
                    command["event_id"] = f"append_{self.append_sequence}"
                async with asyncio.timeout(2):
                    await socket.send(json.dumps(command, ensure_ascii=True))
            except TimeoutError:
                return "disconnected"

    async def _receive(self, socket, stream):
        async for raw in socket:
            if not self._attached():
                return "unauthorized"
            event = json.loads(raw)
            if not isinstance(event, dict):
                continue
            kind = event.get("type")
            if not isinstance(kind, str):
                continue
            if kind == "session.output_audio.delta" and isinstance(event.get("delta"), str):
                if not await self._emit("pcm", stream, data=event["delta"]):
                    break
            elif kind in _TRANSCRIPTS:
                message = {k: event.get(k) for k in ("type", "delta", "start_ms", "end_ms")}
                if not await self._emit("message", stream, message=message):
                    break
            elif kind == "session.delegation.created":
                delegation = event.get("delegation")
                if not isinstance(delegation, dict) or delegation.get("target") != "client":
                    continue
                task = delegation.get("id")
                if not isinstance(task, str) or not 0 < len(task) <= 128 or task in self.delegations:
                    continue
                if len(self.delegations) == 1024:
                    return "session_limit"
                self.delegations.add(task)
                message = {"type": kind, "offset_ms": event.get("offset_ms"), "delegation": {"id": task}}
                if not await self._emit("message", stream, message=message):
                    break
            elif kind == "error" and not self._append_error(event):
                return "provider_error"
            elif kind == "session.closed":
                self.ready = False
                return "closed"
        return "disconnected"

    def _append_error(self, event):
        error = event.get("error")
        if not isinstance(error, dict):
            return False
        if error.get("code") == "context_injection_incomplete":
            return True
        event_id = error.get("client_event_id", event.get("client_event_id"))
        if not isinstance(event_id, str) or not event_id.startswith("append_"):
            return False
        number = event_id.removeprefix("append_")
        return (0 < len(number) <= 20 and number.isascii() and number.isdecimal()
                and 0 < int(number) <= self.append_sequence)

    async def _exchange(self, stream, recent):
        key, config, public = await asyncio.to_thread(self.startup, self.connection.actor.profile_id, recent)
        if not key:
            return "no_key"
        if not self._attached():
            return "unauthorized"
        socket = await self.dial(key)
        self.socket = socket
        if not self._attached():
            return "unauthorized"
        await socket.send(json.dumps({"type": "session.start", "session": config}))
        reply = json.loads(await asyncio.wait_for(socket.recv(), 8))
        if not isinstance(reply, dict) or reply.get("type") != "session.started":
            return "provider_error"
        if not self._attached() or not self._authorize(self.session_id):
            return "unauthorized"
        self.ready = True
        if not await self._emit("message", stream, message={"type": "session.started", **public}):
            return "disconnected"
        sender = asyncio.create_task(self._send(socket))
        receiver = asyncio.create_task(self._receive(socket, stream))
        tasks = (sender, receiver)
        try:
            done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
            return next(iter(done)).result()
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)

    async def _run(self, stream, recent):
        try:
            reason = await self._exchange(stream, recent)
        except NativeLiveOriginError:
            reason = "custom_origin"
        except (OSError, RuntimeError, ValueError, WebSocketException):
            reason = "provider_error"
        finally:
            socket, ready = self.socket, self.ready
            self.socket, self.ready = None, False
            if socket is not None:
                if ready:
                    await _finish(socket)
                with suppress(TimeoutError, OSError, WebSocketException):
                    await socket.close()
            self._reset()
        await self._emit("closed", stream, reason=reason)

    def _reset(self):
        self.stream = self.session_id = self.subscription = self.queue = self.task = None
        self.delegations.clear()
        self.append_sequence = 0

    async def close(self):
        if (task := self.task) is not None:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
            # A close can arrive before the newly scheduled task runs its finally block.
            self._reset()
