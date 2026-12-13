"""Bridge native GPT-Live JSON and PCM frames to a negotiated WebRTC peer."""

from __future__ import annotations

import asyncio
import base64
import json
import sys
from array import array
from collections import deque
from collections.abc import Awaitable, Callable
from fractions import Fraction

_RATE = 24_000
_FRAME_TIME = 0.020
_SAMPLES = _RATE // 50
_TIME_BASE = Fraction(1, _RATE)
_SILENCE = bytes(_SAMPLES * 2)
_BASE64_FRAME_SIZE = 4 * ((len(_SILENCE) + 2) // 3)
_AUDIO_FRAMES = 8
_AUDIO_AGE = _AUDIO_FRAMES * _FRAME_TIME
_EVENT_CAPACITY = 64
_MESSAGE_LIMIT = 128 * 1024
_STARTED = "session.started"
_CLOSE = "session.close"
_CLOSED = "session.closed"
_TRANSCRIPTS = {"session.input_transcript.delta", "session.output_transcript.delta"}
_APPENDS = {"session.thinking.append", "session.commentary.append"}


def _fresh_audio(queue, now):
    while queue:
        queued_at, pcm = queue.popleft()
        if now - queued_at <= _AUDIO_AGE:
            return pcm
    return None


def _pcm_order(pcm):
    # PyAV uses native-endian signed samples. The native voice wire uses LE.
    if sys.byteorder == "little":
        return pcm
    samples = array("h", pcm)
    samples.byteswap()
    return samples.tobytes()


def _microphone_track(queue, loop):
    from aiortc import MediaStreamTrack
    from av import AudioFrame

    class Microphone(MediaStreamTrack):
        kind = "audio"
        deadline = None
        pts = 0

        async def recv(self):
            now = loop.time()
            if self.deadline is None or now - self.deadline > _FRAME_TIME:
                self.deadline = now
            await asyncio.sleep(max(0, self.deadline - now))
            self.deadline += _FRAME_TIME

            # Capture is ordered speech, not replaceable speaker output. Backpressure
            # the producer instead of losing the first words after a reconnect.
            pcm = queue.popleft() if queue else _SILENCE
            frame = AudioFrame(format="s16", layout="mono", samples=_SAMPLES)
            frame.planes[0].update(_pcm_order(pcm))
            frame.sample_rate = _RATE
            frame.time_base = _TIME_BASE
            frame.pts = self.pts
            self.pts += _SAMPLES
            return frame

    return Microphone()


def _parse(raw):
    if not isinstance(raw, str) or len(raw) > _MESSAGE_LIMIT:
        return {}
    if len(raw.encode("utf-8", "replace")) > _MESSAGE_LIMIT:
        return {}
    try:
        event = json.loads(raw)
    except (ValueError, RecursionError):
        return {}
    return event if isinstance(event, dict) and isinstance(event.get("type"), str) else {}


def _fields(value, *, text=(), time=()):
    """Keep only fields understood by the native voice event dialect."""
    if not isinstance(value, dict):
        return {}
    fields = {key: value[key] for key in text if isinstance(value.get(key), str)}
    for key in time:
        number = value.get(key)
        if type(number) in (int, float) and 0 <= number <= 2**53 - 1:
            fields[key] = number
    return fields


def _control_event(event):
    kind = event.get("type")
    if kind == _STARTED:
        session = _fields(event.get("session"), text=("id",))
        return {"type": kind, "engine": "chatgpt-live", "can_interrupt": False,
                **({"session": session} if session else {})}
    if kind in _TRANSCRIPTS and isinstance(event.get("delta"), str):
        return {"type": kind, **_fields(event, text=("delta",), time=("start_ms", "end_ms"))}
    if kind == "session.delegation.created":
        delegation = _fields(event.get("delegation"), text=("id", "target", "type"))
        if delegation.get("target") == "client" and 0 < len(delegation.get("id", "")) <= 128:
            return {"type": kind, "delegation": delegation, **_fields(event, time=("offset_ms",))}
    if kind == "error":
        return {"type": kind, "error": _fields(event.get("error"), text=("code", "client_event_id")),
                **_fields(event, text=("client_event_id",))}
    if kind == _CLOSED:
        usage = _fields(event.get("usage"), time=("seconds",))
        return {"type": kind, **_fields(event, text=("reason",)), **({"usage": usage} if usage else {})}
    return None


class _RTCSocket:
    def __init__(self, peer):
        self._peer = peer
        self._loop = asyncio.get_running_loop()
        self._changed = asyncio.Event()
        self._input = deque(maxlen=_AUDIO_FRAMES)
        self._output = deque(maxlen=_AUDIO_FRAMES)
        self._events = deque()
        self._started = False
        self._closing = False
        self._failure = None
        self._close_task = None
        self._audio_task = None
        self._mic = _microphone_track(self._input, self._loop)
        peer.addTrack(self._mic)
        self._channel = peer.createDataChannel("oai-events")
        self._channel.on("message", self._on_message)
        self._channel.on("close", self._stop)
        peer.on("connectionstatechange", self._on_connection_state)

        peer.on("track", self._on_track)

    def _on_track(self, track):
        if track.kind == "audio" and self._audio_task is None and self._close_task is None:
            self._audio_task = asyncio.create_task(self._read_audio(track))
        else:
            track.stop()

    def _on_connection_state(self):
        if self._peer.connectionState in {"failed", "closed"}:
            self._stop()

    def _on_message(self, raw):
        if self._close_task is not None:
            return
        event = _control_event(_parse(raw))
        if event is None:
            return
        kind = event["type"]
        if self._closing and kind != _CLOSED:
            return
        if kind == _STARTED and self._started:
            return
        if not self._started and kind not in {_STARTED, _CLOSED, "error"}:
            return
        if len(self._events) == _EVENT_CAPACITY:
            self._fail("WebRTC event backlog exceeded")
            return
        self._events.append(json.dumps(event))
        self._changed.set()
        if kind == _STARTED:
            self._started = True
        elif kind == _CLOSED:
            self._stop()

    async def _read_audio(self, track):
        from aiortc.mediastreams import MediaStreamError
        from av import AudioResampler, FFmpegError

        resampler = None
        expected_time = None
        try:
            while True:
                frame = await track.recv()
                if not self._started or self._closing:
                    continue
                frame_time = frame.time
                discontinuity = (frame_time is not None and expected_time is not None
                                 and abs(frame_time - expected_time) > 1 / frame.sample_rate)
                if resampler is None or discontinuity:
                    resampler = AudioResampler(format="s16", layout="mono", rate=_RATE, frame_size=_SAMPLES)
                expected_time = None if frame_time is None else frame_time + frame.samples / frame.sample_rate
                for chunk in resampler.resample(frame):
                    self._queue_audio(chunk)
        except MediaStreamError:
            return
        except (FFmpegError, ValueError):
            self._fail("WebRTC audio conversion failed")

    def _queue_audio(self, frame):
        pcm = bytes(frame.planes[0])[:len(_SILENCE)]  # Exclude PyAV plane padding.
        samples = array("h", pcm)
        # Ignore idle/codec noise so synthetic silence cannot signal assistant speech.
        if max(samples) > 256 or min(samples) < -256:
            self._output.append((self._loop.time(), _pcm_order(pcm)))
            self._changed.set()

    async def send(self, raw: str) -> None:
        event = _parse(raw)
        kind = event.get("type")
        if self._close_task is not None:
            raise ConnectionError("WebRTC socket is closed")
        if kind == "session.start":
            # The SDP exchange already created the session. Legacy callers send this before recv().
            return
        if kind == _CLOSE:
            self._request_close()
            return
        if not self._started or self._closing:
            raise ConnectionError("WebRTC session is unavailable")
        if kind == "session.input_audio.append":
            await self._append_audio(event.get("audio"))
        elif kind in _APPENDS:
            self._append_context(event)
        else:
            raise ValueError("Unsupported WebRTC voice command")

    async def _append_audio(self, audio):
        if not isinstance(audio, str) or len(audio) != _BASE64_FRAME_SIZE:
            raise ValueError("Expected one 20 ms PCM16 frame")
        pcm = base64.b64decode(audio, validate=True)
        if len(pcm) != len(_SILENCE):
            raise ValueError("Expected one 20 ms PCM16 frame")
        # The gateway bounds send time. A stalled peer fails the call rather
        # than admitting a truncated utterance as a complete instruction.
        while len(self._input) >= _AUDIO_FRAMES:
            await asyncio.sleep(_FRAME_TIME / 2)
            if self._closing or self._close_task is not None:
                raise ConnectionError("WebRTC socket is closed")
        self._input.append(pcm)

    def _append_context(self, event):
        content = event.get("content")
        delegation = event.get("delegation_id")
        if not isinstance(content, str) or not content.strip():
            raise ValueError("Expected voice append content")
        if delegation is not None and not isinstance(delegation, str):
            raise ValueError("Invalid voice delegation ID")
        self._send_control({"type": event["type"], "content": content, "delegation_id": delegation,
                            **_fields(event, text=("event_id",))})

    def _send_control(self, event):
        if self._channel.readyState != "open":
            raise ConnectionError("WebRTC data channel is unavailable")
        encoded = json.dumps(event)
        if self._channel.bufferedAmount + len(encoded) > _MESSAGE_LIMIT:
            self._fail("WebRTC send backlog exceeded")
            raise ConnectionError(self._failure)
        self._channel.send(encoded)

    def _request_close(self):
        if self._closing:
            return
        self._closing = True
        self._input.clear()
        self._output.clear()
        if self._channel.readyState == "open":
            self._send_control({"type": _CLOSE})
        else:
            self._stop()

    async def _receive(self):
        while True:
            if self._events:
                return self._events.popleft()
            if self._close_task is not None:
                if self._failure:
                    raise ConnectionError(self._failure)
                return None
            pcm = _fresh_audio(self._output, self._loop.time())
            if pcm is not None:
                return json.dumps({"type": "session.output_audio.delta", "delta": base64.b64encode(pcm).decode("ascii")})
            self._changed.clear()
            await self._changed.wait()

    async def recv(self) -> str:
        raw = await self._receive()
        if raw is None:
            raise ConnectionError("WebRTC socket is closed")
        return raw

    def __aiter__(self):
        return self

    async def __anext__(self) -> str:
        raw = await self._receive()
        if raw is None:
            raise StopAsyncIteration
        return raw

    def _fail(self, reason):
        self._failure = reason
        self._stop()

    def _stop(self):
        if self._close_task is None:
            self._closing = True
            self._input.clear()
            self._output.clear()
            self._close_task = asyncio.create_task(self._close_peer())
            self._changed.set()

    async def _close_peer(self):
        if self._audio_task is not None:
            self._audio_task.cancel()
            await asyncio.gather(self._audio_task, return_exceptions=True)
        self._mic.stop()
        await self._peer.close()

    async def close(self) -> None:
        self._events.clear()
        self._stop()
        close_task = self._close_task
        assert close_task is not None
        try:
            await asyncio.shield(close_task)
        except asyncio.CancelledError:
            await asyncio.shield(close_task)
            raise


async def connect_rtc(negotiate: Callable[[str], Awaitable[str]]) -> _RTCSocket:
    """Apply the subscription negotiator's answer and return a native voice socket.

    The first ``recv()`` observes the provider's data-channel handshake. The
    caller owns negotiation and handshake deadlines and closes the socket on exit.
    """
    from aiortc import RTCConfiguration, RTCPeerConnection, RTCSessionDescription
    from aiortc.exceptions import OperationError

    class PrivatePeer(RTCPeerConnection):
        # aiortc 1.17 sends full local and remote SDP through this debug hook.
        def _RTCPeerConnection__log_debug(self, message, *args):
            pass

    peer = PrivatePeer(RTCConfiguration(iceServers=[]))
    socket = None
    try:
        socket = _RTCSocket(peer)
        await peer.setLocalDescription(await peer.createOffer())
        answer = await negotiate(peer.localDescription.sdp)
        if not isinstance(answer, str) or not answer.strip():
            raise ValueError("Expected a WebRTC SDP answer")
        try:
            await peer.setRemoteDescription(RTCSessionDescription(sdp=answer, type="answer"))
        except (AssertionError, AttributeError, IndexError, OperationError, TypeError, ValueError):
            raise ValueError("Invalid WebRTC SDP answer") from None
        return socket
    except BaseException:
        if socket is not None:
            await socket.close()
        else:
            await peer.close()
        raise
