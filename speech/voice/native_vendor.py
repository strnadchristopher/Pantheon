"""Shared PCM and transcript handling for native voice WebSockets."""

from __future__ import annotations

import asyncio
import base64
import json
import struct
from abc import ABC, abstractmethod
from collections import deque
from typing import Any

PCM_BYTES = 960
FRAME_MS = 20
_HANDOFF_WINDOW_MS = 4000
_MAX_TRANSCRIPT = 2500


def object_field(value: Any) -> dict:
    return value if isinstance(value, dict) else {}


def array_field(value: Any) -> list:
    return value if isinstance(value, list) else []


def event_id(value: Any) -> str:
    # A provider call ID is opaque, bounded, and never interpreted as text or a URL.
    return value if isinstance(value, str) and 0 < len(value) <= 128 and value.isascii() else ""


def drop_stale_progress(waiting: deque) -> None:
    """Hermes' answer is here: a status note or progress line still waiting behind the voice would
    be said around the answer as if the task were still running, and the voice would restate the
    answer from it. Only other results stay queued."""
    kept = [event for event in waiting if event.get("final")]
    waiting.clear()
    waiting.extend(kept)


def pcm16_at_16khz(frame: bytes) -> bytes:
    """Convert each 20 ms 24 kHz frame to 16 kHz by averaging over the target sample intervals."""
    samples = struct.unpack("<480h", frame)
    out = []
    for left, middle, right in zip(samples[::3], samples[1::3], samples[2::3]):
        out.extend(((2 * left + middle) // 3, (middle + 2 * right) // 3))
    return struct.pack("<320h", *out)


class AudioClock:
    """Stream-relative microphone time and recent speech windows, measured from uploaded PCM."""

    def __init__(self):
        self.now = 0
        self.floor = 0.0
        self.start = self.end = 0
        self.voiced_ms = 0
        self.previous: deque[tuple[int, int]] = deque(maxlen=8)

    def feed(self, frame: bytes):
        start = self.now
        self.now += FRAME_MS
        samples = struct.unpack("<480h", frame)
        level = (sum(sample * sample for sample in samples) / len(samples)) ** 0.5 / 32768
        if level > max(0.012, self.floor * 3.2):
            if self.voiced_ms and start - self.end >= 700:
                if self.voiced_ms >= 120:
                    self.previous.append((self.start, self.end))
                self.voiced_ms = 0
            if self.voiced_ms == 0:
                self.start = start
            self.end = self.now
            self.voiced_ms += FRAME_MS
        elif not self.voiced_ms or self.now - self.end >= 700:
            self.floor = self.floor * 0.95 + level * 0.05

    def window(self, start: int | None = None, end: int | None = None) -> tuple[int, int] | None:
        """Require a unique recent utterance overlapping a timed VAD interval."""
        candidates = list(self.previous)
        if self.voiced_ms >= 120:
            candidates.append((self.start, self.end))
        if start is None and end is None:
            if not candidates or self.now - self.end < 100:
                return None
            candidates = candidates[-1:]
        else:
            start = start if start is not None else max(0, self.now - _HANDOFF_WINDOW_MS)
            end = end if end is not None else self.now
            candidates = [(first, last) for first, last in candidates if first < end and last > start]
        valid = [(first, last) for first, last in candidates
                 if self.now - last <= _HANDOFF_WINDOW_MS and last - first <= 15_000]
        return valid[0] if len(valid) == 1 else None


class NativeVendor(ABC):
    """A vendor socket presenting the existing native relay's JSON dialect."""

    can_interrupt = False
    idle_audio = None

    def __init__(self, socket, setup):
        self.socket = socket
        self.setup = setup
        self.clock = AudioClock()
        self.events: deque[dict] = deque()
        self.audio = bytearray()
        self.output_ms = 0
        self.used_input_end = 0
        self.writes = asyncio.Lock()

    @abstractmethod
    async def microphone(self, pcm: bytes, encoded: str):
        """Send one authorized microphone frame."""

    @abstractmethod
    async def append(self, event: dict):
        """Relay a status update or a line of commentary."""

    @abstractmethod
    async def receive(self, event: dict):
        """Normalize one vendor event and send any required protocol receipt."""

    async def interrupt(self):
        raise NotImplementedError

    async def transmit(self, *events):
        async with self.writes:
            async with asyncio.timeout(2):
                for event in events:
                    await self.socket.send(json.dumps(event, ensure_ascii=True))

    async def send(self, raw):
        event = json.loads(raw)
        kind = event["type"]
        if kind == "session.start":
            await self.transmit(self.setup)
        elif kind == "session.input_audio.append":
            pcm = base64.b64decode(event["audio"], validate=True)
            self.clock.feed(pcm)
            await self.microphone(pcm, event["audio"])
        elif kind in {"session.thinking.append", "session.commentary.append"}:
            await self.append(event)
        elif kind == "session.interrupt" and self.can_interrupt:
            await self.interrupt()
        elif kind == "session.speech.drop":
            await self.drop_queued()

    async def drop_queued(self):
        """The request a queued result answered was replaced: results still waiting behind the
        voice are dropped, so the voice never reads one after the correction."""
        waiting = getattr(self, "appends", None)
        if waiting:
            kept = [event for event in waiting if not event.get("final")]
            waiting.clear()
            waiting.extend(kept)

    async def recv(self):
        while not self.events:
            event = object_field(json.loads(await self.socket.recv()))
            await self.receive(event)
        return json.dumps(self.events.popleft(), ensure_ascii=True)

    def __aiter__(self):
        return self

    async def __anext__(self):
        return await self.recv()

    async def close(self):
        await self.socket.close()

    def emit(self, kind, **fields):
        self.events.append({"type": kind, **fields})

    def output_audio(self, encoded):
        if not isinstance(encoded, str) or len(encoded) > 128 * 1024:
            return
        pcm = base64.b64decode(encoded, validate=True)
        if len(pcm) % 2:
            return
        self.audio.extend(pcm)
        self.output_ms = max(self.output_ms, self.clock.now) + len(pcm) // 48
        end = len(self.audio) - len(self.audio) % PCM_BYTES
        for offset in range(0, end, PCM_BYTES):
            frame = base64.b64encode(self.audio[offset:offset + PCM_BYTES]).decode("ascii")
            self.emit("session.output_audio.delta", delta=frame)
        del self.audio[:end]

    def finish_audio(self):
        if self.audio:
            frame = base64.b64encode(self.audio.ljust(PCM_BYTES, b"\0")).decode("ascii")
            self.emit("session.output_audio.delta", delta=frame)
            self.audio.clear()

    def output_transcript(self, text):
        if isinstance(text, str) and text and len(text) <= _MAX_TRANSCRIPT:
            end = max(self.clock.now, self.output_ms)
            self.emit("session.output_transcript.delta", delta=text, start_ms=end, end_ms=end)

    def input_transcript(self, text, window):
        if not isinstance(text, str) or not text.strip() or len(text) > _MAX_TRANSCRIPT or not window:
            return False
        start, end = window
        if start < self.used_input_end:
            return False
        self.emit("session.input_transcript.delta", delta=text, start_ms=start, end_ms=end)
        return True

    def delegate(self, call, window):
        start, end = window
        if self.used_input_end > start or self.clock.now - end > _HANDOFF_WINDOW_MS:
            return False
        self.used_input_end = end
        self.emit("session.delegation.created", offset_ms=end, delegation={"id": call, "target": "client"})
        return True
