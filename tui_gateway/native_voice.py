"""A single live voice stream owned by an authenticated gateway connection."""
from __future__ import annotations

import asyncio
import base64
import json
import logging
import re
import sqlite3
from time import monotonic
from contextlib import suppress
from pathlib import Path

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosedOK, InvalidStatus

from gateway.session_contract import SessionRef
from hermes_cli import projects_db
from hermes_cli.profiles import read_profile_meta
from hermes_constants import profile_name_for_home
from persistence.core.errors import AuthorityRefusal
from speech.voice import elevenlabs_live, gemini_live, grok_live, live_nous, live_webrtc
from speech.voice.live import NATIVE_LIVE_URL, NativeLiveOriginError, native_live_config, native_live_credentials
from speech.voice.live_auth import (
    KIND_API_KEY, KIND_NOUS, KIND_SUBSCRIPTION, BillingChoice, KeyRejected, LiveAllowance, LiveOriginError,
    NousRefused)
from speech.voice.live_policy import MissingLiveCredential, voice_section
from speech.voice.native_gemini import GeminiVoice
from speech.voice.native_realtime import RealtimeVoice
from speech.voice.native_vendor import PCM_BYTES
from tui_gateway.launch_profile_policy import profile_config_scope

_GPT_LIVE = "gpt-live"
_CHATGPT_LIVE = "chatgpt-live"
# GPT-Live billed to the user's Nous credits through the Nous tool gateway (upstream #169675).
_NOUS_LIVE = "nous-live"
_GEMINI_LIVE = "gemini-live"
_GPT_ENGINES = {_GPT_LIVE, _CHATGPT_LIVE, _NOUS_LIVE}
_RTC_ENGINES = {_CHATGPT_LIVE, _NOUS_LIVE}
_ENGINES = _GPT_ENGINES | {_GEMINI_LIVE, "elevenlabs-live", "grok-live"}
# An engine that ended a call this way never started it: a call that named no engine tries the next.
_FALL_THROUGH = frozenset({"no_key", "missing_credential", "api_key_rejected", "provider_error", "allowance",
                           "billing_choice", "missing_webrtc", "custom_origin", "nous_refused",
                           "nous_refused_401", "nous_refused_403", "nous_refused_429", "closed"})
_APPEND_EVENTS = {"session.thinking.append", "session.commentary.append"}
_TRANSCRIPTS = {"session.input_transcript.delta", "session.output_transcript.delta"}
# A refused key's setting name (``KeyRejected.key``): an env var or a ``voice.*`` config path.
_KEY_NAME = re.compile(r"[A-Za-z][A-Za-z0-9_.]{0,63}")
# Nous gateway closes still running after their call ended (held so they are not collected).
_RELEASES: set[asyncio.Task] = set()
# Microphone frames (20 ms each) held while the event loop is busy or a reconnected call catches up on
# what was said meanwhile. One second of it ended calls on any longer stall.
_INPUT_FRAMES = 1500
_log = logging.getLogger(__name__)
# WebSocket DEBUG includes request headers, URLs, and audio payloads.
_VENDOR_LOG = logging.Logger("hermes.voice.vendor", level=logging.CRITICAL + 1)


async def _patient(work, seconds):
    """``wait_for``, except that a stalled event loop does not count as a silent peer: every timer is
    overdue when it wakes, before the frames that arrived meanwhile are read."""
    task = asyncio.ensure_future(work)
    try:
        done, _ = await asyncio.wait({task}, timeout=seconds)
        if not done:
            done, _ = await asyncio.wait({task}, timeout=1)
        if not done:
            raise TimeoutError
        return task.result()
    finally:
        task.cancel()


class MissingWebRTC(RuntimeError):
    """The optional native media transport is unavailable."""


class _FixedOrigin(connect):
    def process_redirect(self, exc):
        return exc


async def _dial_websocket(url, **options):
    return await _FixedOrigin(
        url, proxy=None, open_timeout=8, close_timeout=1, max_size=128 * 1024,
        max_queue=8, compression=None, logger=_VENDOR_LOG, **options,
    )


async def _connect(key):
    return await _dial_websocket(NATIVE_LIVE_URL, additional_headers={"Authorization": f"Bearer {key}"})


async def _finish(socket):
    with suppress(Exception):
        async with asyncio.timeout(0.75):
            await socket.send('{"type":"session.close"}')
            async for raw in socket:
                event = json.loads(raw)
                if isinstance(event, dict) and event.get("type") == "session.closed":
                    break


def _public_session(path):
    name = read_profile_meta(path).get("display_name") or profile_name_for_home(path)
    identity = (name if name and name != "default" else "Hermes")[:120]
    projects = []
    db = path / "projects.db"
    if db.is_file():
        with suppress(sqlite3.Error), projects_db.connect_closing(db) as conn:
            rows = conn.execute("SELECT name FROM projects WHERE archived = 0 ORDER BY created_at LIMIT 12")
            projects = [" ".join(row["name"].split())[:100] for row in rows]
    return {"agent": identity, "projects": projects}


def _startup(home, recent):
    path = Path(home)
    with profile_config_scope(path):
        live_webrtc.require_native_billing(KIND_API_KEY)
        key = native_live_credentials()
        public = _public_session(path)
        return key, native_live_config(public["agent"], recent), public


def _provider_startup(home, recent, engine, billing=None):
    path = Path(home)
    with profile_config_scope(path):
        public = _public_session(path)
        if engine == _CHATGPT_LIVE:
            live_webrtc.require_native_billing(KIND_SUBSCRIPTION)
            config = live_webrtc.chatgpt_session_config(native_live_config(public["agent"], recent))
            return config, public
        if engine == _NOUS_LIVE:
            live_webrtc.require_native_billing(KIND_NOUS)
            return live_webrtc.nous_session_config(native_live_config(public["agent"], recent)), public
        history = [{"role": role, "text": body} for role, body in recent]
        if engine == _GEMINI_LIVE:
            return gemini_live.create_gemini_session(history, native=True), public
        if engine == "grok-live":
            return grok_live.create_grok_session(voice_section(), history, native=True, billing=billing), public
        return elevenlabs_live.create_elevenlabs_session(voice_section(), history, native=True), public


def _negotiate_chatgpt(home, config, sdp_offer):
    with profile_config_scope(home):
        result = live_webrtc.create_chatgpt_webrtc_session(sdp_offer, config=config)
        return result["transport"]["sdp"]


def _negotiate_nous(home, config, sdp_offer):
    """The SDP answer and the gateway session to close at hang-up (the credential that opened it)."""
    with profile_config_scope(home):
        result, cred = live_webrtc.open_nous_webrtc_session(sdp_offer, config)
        return result["transport"]["sdp"], (cred, result["session"]["id"])


def _release_nous(home, release):
    cred, session_id = release
    with profile_config_scope(home):
        return live_nous.release_session(cred, session_id)


def _provider_audio(value):
    if not isinstance(value, str) or not 0 < len(value) <= 128 * 1024:
        return None
    with suppress(ValueError):
        size = len(base64.b64decode(value, validate=True))
        if size and size % 2 == 0:
            return value
    return None


def _history(value):
    if not isinstance(value, list):
        return []
    return [
        (row[0], row[1][:750]) for row in value[-8:]
        if isinstance(row, list) and len(row) == 2 and row[0] in ("user", "assistant")
        and isinstance(row[1], str) and row[1].strip()
    ]


_LOCAL_QUESTIONS = {
    "repeat the result", "what was the result", "read the result", "status", "what's the status",
    "what is the status", "how far along are you", "how is it going", "are you done", "is it done", "any progress",
}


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
        self.delegations = {}
        self.reply_window = None
        self.input_tail = ""
        self.input_end = -1
        self.engine = _GPT_LIVE
        self.billing = None
        self.explicit_engine = False
        self.auto = self.started = False
        self.append_sequence = 0
        # (credential, gateway session id) of a GPT-Live call on Nous credits, closed at hang-up.
        self.release = None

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

    async def _write_audio_frame(self, kind, stream, **fields):
        return await self.write({"audio_in": kind, "stream": stream, **fields})

    async def handle(self, frame):
        stream, op = frame.get("stream"), frame.get("voice_live")
        if type(stream) is not int or not 0 < stream < 2**64:
            return
        if op == "open":
            session_id = frame.get("session_id")
            if self.task is not None or not isinstance(session_id, str) or not self._authorize(session_id):
                await self._write_audio_frame("closed", stream, reason="unauthorized")
                return
            self.stream, self.session_id = stream, session_id
            self.subscription = self.connection.subscriptions[session_id]
            if frame.get("subscription_id", self.subscription) != self.subscription:
                self._reset()
                await self._write_audio_frame("closed", stream, reason="unauthorized")
                return
            engine = frame.get("engine", _GPT_LIVE)
            # ``auto_engine: true`` without ``engine`` (G6): the gateway picks, and falls through engines
            # that cannot start. A frame naming an engine keeps exactly that engine.
            self.auto = frame.get("auto_engine") is True and "engine" not in frame
            if not isinstance(engine, str) or engine not in _ENGINES:
                self._reset()
                await self._write_audio_frame("closed", stream, reason="unsupported_engine")
                return
            # The billing source the client disclosed before consent (Grok only: the GPT engines
            # name theirs, gpt-live the key and chatgpt-live the ChatGPT plan).
            billing = frame.get("billing")
            if billing is not None and (engine != "grok-live" or billing not in (KIND_API_KEY, KIND_SUBSCRIPTION)):
                self._reset()
                await self._write_audio_frame("closed", stream, reason="unsupported_engine")
                return
            self.engine = engine
            self.billing = billing
            self.explicit_engine = "engine" in frame and not self.auto
            self.queue = asyncio.Queue(_INPUT_FRAMES)
            self.task = asyncio.create_task(self._run(stream, _history(frame.get("history"))))
            return
        if stream != self.stream:
            return
        if op == "close":
            await self.close()
            return
        if not self._attached():
            await self.close()
            await self._write_audio_frame("closed", stream, reason="unauthorized")
            return
        queue = self.queue
        if not self.ready or queue is None:
            return
        event = self._command(op, frame)
        if event is not None:
            try:
                queue.put_nowait(event)
            except asyncio.QueueFull:
                _log.warning("live voice ended engine=%s reason=backlog", self.engine)
                await self.close()
                await self._write_audio_frame("closed", stream, reason="backlog")

    def _track_question(self, start, end, delta):
        # A provider can transcribe a question without issuing a delegation.
        # Only the latest matching input may receive one spoken response. The
        # native client also checks the complete utterance against mic audio.
        if end <= self.input_end:
            return
        if self.input_end < 0 or start - self.input_end > 500:
            self.input_tail = ""
        self.input_tail = (self.input_tail + delta)[-100:]
        self.input_end = end
        text = self.input_tail.lower().strip().rstrip(".!?,").removeprefix("please ")
        text = text.removesuffix(" please").rstrip(",")
        self.reply_window = (end, monotonic() + 10) if text in _LOCAL_QUESTIONS else None

    def _command(self, op, frame):
        if op == "pcm":
            audio = frame.get("data")
            if isinstance(audio, str) and len(audio) == 1280:
                with suppress(ValueError):
                    if len(base64.b64decode(audio, validate=True)) == PCM_BYTES:
                        return {"type": "session.input_audio.append", "audio": audio}
        elif op == "interrupt" and getattr(self.socket, "can_interrupt", False):
            return {"type": "session.interrupt"}
        elif op == "drop_queued" and self.engine not in _GPT_ENGINES:
            # A correction, newer request or cancel replaced the request: a result still waiting
            # behind the voice in this bridge is not read after it (GPT-Live keeps no such queue).
            return {"type": "session.speech.drop"}
        elif op == "send":
            message = frame.get("message")
            if not isinstance(message, dict):
                return None
            kind, task, content = (message.get(k) for k in ("type", "delegation_id", "content"))
            if "reply_to_ms" in message:
                offset = message["reply_to_ms"]
                if (self.reply_window and type(offset) is int and offset == self.reply_window[0]
                        and monotonic() < self.reply_window[1] and "delegation_id" not in message
                        and kind == "session.commentary.append" and isinstance(content, str)
                        and content.strip() and len(content.encode("utf-8", "replace")) <= 1200):
                    self.reply_window = None
                    return {"type": kind, "delegation_id": None, "content": content}
                return None
            if isinstance(kind, str) and kind in _APPEND_EVENTS and isinstance(task, str) and self.delegations.get(task) is False:
                if isinstance(content, str) and content.strip() and len(content.encode("utf-8", "replace")) <= 1200:
                    # Terminal is a native bridge hint. The streaming APIs consume their normal
                    # commentary events, and legacy GPT-Live never sees a new wire field.
                    if (self.engine not in _GPT_ENGINES
                            and kind == "session.commentary.append" and message.get("final") is True):
                        self.delegations[task] = True
                    return {"type": kind, "delegation_id": task, "content": content}
        return None

    async def _send(self, socket):
        queue = self.queue
        if queue is None:
            return "disconnected"
        gpt_wire = self.engine in _GPT_ENGINES
        idle = 8 if gpt_wire else socket.idle_audio
        while True:
            try:
                command = await _patient(queue.get(), idle)
            except TimeoutError:
                if not self._attached():
                    return "unauthorized"
                if gpt_wire:
                    return "disconnected"
                await socket.keepalive()
                continue
            if not self._attached():
                return "unauthorized"
            if gpt_wire and command["type"] in _APPEND_EVENTS:
                self.append_sequence += 1
                command["event_id"] = f"append_{self.append_sequence}"
            await _patient(socket.send(json.dumps(command, ensure_ascii=True)), 2)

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
            if kind == "session.output_audio.delta":
                audio = _provider_audio(event.get("delta"))
                if audio and not await self._write_audio_frame("pcm", stream, data=audio):
                    break
            elif kind in _TRANSCRIPTS:
                delta, start, end = (event.get(k) for k in ("delta", "start_ms", "end_ms"))
                if (not isinstance(delta, str) or not 0 < len(delta) <= 2500
                        or type(start) is not int or type(end) is not int or not 0 <= start <= end < 2**64):
                    continue
                if kind == "session.input_transcript.delta":
                    self._track_question(start, end, delta)
                message = {"type": kind, "delta": delta, "start_ms": start, "end_ms": end}
                if not await self._write_audio_frame("message", stream, message=message):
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
                offset = event.get("offset_ms")
                if type(offset) is not int or not 0 <= offset < 2**64:
                    continue
                self.delegations[task] = False
                message = {"type": kind, "offset_ms": offset, "delegation": {"id": task}}
                if not await self._write_audio_frame("message", stream, message=message):
                    break
            elif kind == "error" and not self._append_error(event):
                return "provider_error"
            elif kind == "session.closed":
                self.ready = False
                return "allowance" if event.get("reason") == "allowance" else (
                    "provider_error" if event.get("reason") == "provider_error" else "closed"
                )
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

    async def _connect_chatgpt(self, home, config):
        async def negotiate(sdp_offer):
            if not self._attached():
                raise RuntimeError("Voice attachment expired")
            return await asyncio.to_thread(_negotiate_chatgpt, home, config, sdp_offer)

        try:
            from speech.voice.native_rtc import connect_rtc  # ty: ignore[import-not-found]

            return await connect_rtc(negotiate, live_webrtc.CHATGPT_WIRE_PROTOCOL)
        except ImportError:
            raise MissingWebRTC from None

    async def _connect_nous(self, home, config):
        """GPT-Live on Nous credits: the Live API's own events over WebRTC through the gateway.
        The opened gateway session is remembered so hang-up closes it (``_release``)."""
        async def negotiate(sdp_offer):
            if not self._attached():
                raise RuntimeError("Voice attachment expired")
            answer, self.release = await asyncio.to_thread(_negotiate_nous, home, config, sdp_offer)
            return answer

        try:
            from speech.voice.native_rtc import connect_rtc  # ty: ignore[import-not-found]

            return await connect_rtc(negotiate)
        except ImportError:
            raise MissingWebRTC from None

    @staticmethod
    async def _release(home, release):
        """One best-effort close of a Nous gateway session at hang-up (the gateway's sweep settles a
        missed one). Never raises: the call is already over."""
        if not release[1]:
            return
        with suppress(Exception):
            async with asyncio.timeout(25):
                await asyncio.to_thread(_release_nous, home, release)

    async def _open(self, home, recent):
        if self.engine == _GPT_LIVE:
            key, config, public = await asyncio.to_thread(self.startup, home, recent)
            if not key:
                raise MissingLiveCredential
            if not self._attached():
                return None, {}, {}
            return await self.dial(key), config, public
        grant, public = await asyncio.to_thread(_provider_startup, home, recent, self.engine, self.billing)
        if not self._attached():
            return None, {}, {}
        if self.engine == _CHATGPT_LIVE:
            return await self._connect_chatgpt(home, grant), grant, public
        if self.engine == _NOUS_LIVE:
            return await self._connect_nous(home, grant), grant, public
        if self.engine == _GEMINI_LIVE:
            return await GeminiVoice.connect(grant, _dial_websocket), {}, public
        return await RealtimeVoice.connect(self.engine, grant, _dial_websocket), {}, public

    async def _exchange(self, stream, recent):
        async with asyncio.timeout(40):
            socket, config, public = await self._open(self.connection.actor.profile_id, recent)
            self.socket = socket
            if socket is None or not self._attached():
                return "unauthorized"
            async with asyncio.timeout(8):
                await socket.send(json.dumps({"type": "session.start", "session": config}))
                reply = json.loads(await socket.recv())
        if not isinstance(reply, dict) or reply.get("type") != "session.started":
            if isinstance(reply, dict) and reply.get("reason") == "allowance":
                return "allowance"
            return "provider_error"
        if not self._attached() or not self._authorize(self.session_id):
            return "unauthorized"
        self.ready = self.started = True
        started = {"type": "session.started", **public, "engine": self.engine,
                   "can_interrupt": bool(getattr(socket, "can_interrupt", False))}
        if not await self._write_audio_frame("message", stream, message=started):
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
        """One call. A client that named no engine gets the gateway's choice (``voice_default``): the
        engine Settings pins, else the last one that worked, else the default order; an engine that
        cannot start hands the call to the next one. The first that starts is remembered."""
        from tui_gateway import voice_default
        home = self.connection.actor.profile_id if self.connection is not None else None
        engines = voice_default.candidates(home) if self.auto and home is not None else [self.engine]
        reason, detail = "provider_error", {}
        began = monotonic()
        try:
            for index, engine in enumerate(engines):
                self.engine, self.started = engine, False
                reason, detail = await self._attempt(stream, recent)
                if self.started:
                    if self.auto:
                        voice_default.remember(home, engine)
                    break
                if reason not in _FALL_THROUGH or index == len(engines) - 1 or not self._attached():
                    break
                await self._end_attempt(home)
        finally:
            try:
                await self._end_attempt(home)
            finally:
                _log.info("live voice ended engine=%s reason=%s started=%s seconds=%.1f",
                          self.engine, reason, self.started, monotonic() - began)
                self._reset()
        await self._write_audio_frame("closed", stream, reason=reason, **detail)

    async def _attempt(self, stream, recent):
        """One engine's call: ``(reason it ended, detail)``."""
        detail = {}
        try:
            reason = await self._exchange(stream, recent)
        except (NativeLiveOriginError, LiveOriginError):
            reason = "custom_origin"
        except BillingChoice:
            # Settings → Voice pins this engine to the other credential.
            reason = "billing_choice"
        except KeyRejected as exc:
            # The vendor refused the key: say so and name the one setting to replace (an env var
            # or a voice.* path, never vendor text).
            reason = "api_key_rejected"
            if _KEY_NAME.fullmatch(exc.key or ""):
                detail = {"key": exc.key}
        except MissingLiveCredential:
            reason = "missing_credential" if self.explicit_engine else "no_key"
        except MissingWebRTC:
            reason = "missing_webrtc"
        except LiveAllowance:
            reason = "allowance"
        except NousRefused as exc:
            # The Nous tool gateway refused: not entitled, too many calls open, or the login.
            reason = f"nous_refused_{exc.status}" if exc.status in (401, 403, 429) else "nous_refused"
        except InvalidStatus as exc:
            reason = "allowance" if exc.response.status_code == 429 else "provider_error"
        except (ConnectionClosedOK, StopAsyncIteration):
            reason = "closed"
        except Exception:  # health: allow BLE001 -- the vendor boundary redacts all exception payloads
            # Vendor exceptions can contain tokens, SDP, or untrusted response text.
            reason = "provider_error"
        return reason, detail

    async def _end_attempt(self, home):
        """Close this engine's socket and release its Nous session; the call's stream stays open."""
        socket, ready = self.socket, self.ready
        self.socket, self.ready = None, False
        try:
            if socket is not None:
                try:
                    if ready and self.engine in _GPT_ENGINES:
                        await _finish(socket)
                finally:
                    with suppress(Exception):
                        async with asyncio.timeout(2):
                            await socket.close()
        finally:
            release, self.release = self.release, None
            if release is not None and home is not None:
                # Closing the Nous gateway session must not hold up the client's "closed".
                closing = asyncio.get_running_loop().create_task(self._release(home, release))
                _RELEASES.add(closing)
                closing.add_done_callback(_RELEASES.discard)

    def _reset(self):
        self.stream = self.session_id = self.subscription = self.queue = self.task = None
        self.delegations.clear()
        self.reply_window = None
        self.input_tail = ""
        self.input_end = -1
        self.append_sequence = 0
        self.engine = _GPT_LIVE
        self.billing = None
        self.explicit_engine = False

    async def close(self):
        if (task := self.task) is not None:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
            # A close can arrive before the newly scheduled task runs its finally block.
            self._reset()
