"""Native Gemini streaming adapted from Hermes Desktop's v1.0.3 gemini-live.ts."""

from __future__ import annotations

import base64
import re
from collections import deque
from time import monotonic
from urllib.parse import urlencode

from speech.voice import gemini_live
from speech.voice.live_auth import LiveOriginError
from speech.voice.native_vendor import (NativeVendor, array_field, drop_stale_progress, event_id, object_field,
                                        pcm16_at_16khz)


_NO_SPEECH = re.compile(r"<no speech>(\{[^}]*\})?", re.IGNORECASE)
# A tool call Gemini transcribed as speech, with its glued run of stray non-ASCII characters
# ("াবাদcall:ask_hermes{request:What's the weather"), up to its `}` or the chunk's end (still open).
# ASCII word boundaries, as the vendor glues non-ASCII letters straight onto "call".
_TOOL_CALL = re.compile(r"[^\s\x00-\x7f]*\bcall:\s*[a-z_]+\s*\{[^}]*(\}|$)", re.IGNORECASE | re.ASCII)
# A chunk ending where a tool call may be starting ("…call", "…call:ask_hermes"): held back.
_PARTIAL_CALL = re.compile(r"[^\s\x00-\x7f]*\bcall(:\s*[a-z_]*\s*)?$", re.IGNORECASE | re.ASCII)
_OPEN_LEAK_MAX_CHARS = 200
_REPLY_START_S = 3.0


class CaptionFilter:
    """Gemini Live's output transcription, cleaned to the words the voice said (upstream
    gemini-live-captions.ts). A leaked tool call may arrive split before its `{`, with its `}`
    chunks later, or never closed; `<no speech>` tokens are dropped too."""

    def __init__(self):
        self.reset()

    def reset(self):
        self.open = False
        self.open_chars = 0
        self.held = ""

    def push(self, chunk: str, with_audio: bool) -> str:
        """The spoken text of one chunk. ``with_audio``: it came with model audio (speech; a leak
        arrives without), which ends an open leak."""
        text, self.held = self.held + chunk, ""
        if self.open:
            text = self._leak_tail(text, len(chunk), with_audio)

        def drop(leak):
            self.open = not leak.group(1)
            self.open_chars = len(leak.group(0))
            return ""

        text = _TOOL_CALL.sub(drop, _NO_SPEECH.sub("", text))
        partial = None if self.open else _PARTIAL_CALL.search(text)
        if partial:
            self.held = partial.group(0)
            text = text[:partial.start()]
        return text

    def end(self) -> str:
        """The turn ended: whatever was held is speech after all."""
        held = self.held
        self.reset()
        return _NO_SPEECH.sub("", held)

    def _leak_tail(self, text: str, chunk_chars: int, with_audio: bool) -> str:
        close = text.find("}")
        if close >= 0:
            self.open = False
            return text[close + 1:]
        self.open_chars += chunk_chars
        if with_audio or self.open_chars > _OPEN_LEAK_MAX_CHARS:
            self.open = False
            return text if with_audio else ""
        return ""


class GeminiVoice(NativeVendor):
    @classmethod
    async def connect(cls, grant, dial):
        if grant["ws_url"] != gemini_live.WS_URL or not gemini_live.valid_model_id(grant["model"]):
            raise LiveOriginError("Gemini Live WebSocket endpoint refused")
        url = gemini_live.WS_URL + "?" + urlencode({"access_token": grant["token"]})
        socket = await dial(url)
        return cls(socket, {"setup": {"model": f"models/{grant['model']}"}})

    def __init__(self, socket, setup):
        super().__init__(socket, setup)
        self.call = ""
        self.call_floor = 0
        self.closed_input = -1
        self.acknowledged = False
        self.seen: deque[str] = deque(maxlen=128)
        self.input_text = ""
        self.input_anchor = None
        self.finished_input = False
        self.busy = False
        self.appends: deque[dict] = deque()
        self.captions = CaptionFilter()
        # A result went out and Gemini's reply to it has not started: until then (bounded) the next
        # one waits, as text sent before the reply starts interrupts it and only the last is said.
        self.reply_due = 0.0
        self.reading_result = False

    async def microphone(self, pcm, encoded):
        encoded = base64.b64encode(pcm16_at_16khz(pcm)).decode("ascii")
        await self.transmit({"realtimeInput": {"audio": {"data": encoded, "mimeType": "audio/pcm;rate=16000"}}})

    async def append(self, event):
        if event.get("final"):
            drop_stale_progress(self.appends)
        if len(self.appends) == 32:
            raise RuntimeError("Voice output backlog")
        self.appends.append(event)
        await self._drain_appends()

    async def drop_queued(self):
        reading = self.busy and self.reading_result
        await super().drop_queued()
        if reading:
            # Gemini cannot be cancelled: tell it the result it is saying predates the change.
            self.reading_result = False
            await self.transmit({"clientContent": {"turnComplete": False, "turns": [{"role": "user", "parts": [
                {"text": "[Task status] The result you are reading predates the user's latest change. "
                         "Stop reading it and do not repeat it; the new result follows."}]}]}})

    def _held(self):
        # Busy with a reply, or waiting (at most _REPLY_START_S) for the reply to a sent result.
        if self.reply_due and monotonic() >= self.reply_due:
            # No reply started: the queue must not strand behind it.
            self.busy = self.reading_result = False
            self.reply_due = 0.0
        return self.busy

    async def _drain_appends(self):
        while self.appends and not self._held():
            event = self.appends.popleft()
            text = event["content"]
            if event["type"] == "session.thinking.append":
                await self.transmit({"clientContent": {"turnComplete": False, "turns": [
                    {"role": "user", "parts": [{"text": f"[Task status] {text}"}]},
                ]}})
            else:
                self.busy = self.reading_result = True
                self.reply_due = monotonic() + _REPLY_START_S
                await self.transmit({"realtimeInput": {"text": f"[Task result] {text}"}})

    async def _ack(self, call, status):
        await self.transmit({"toolResponse": {"functionResponses": [
            {"id": call, "name": "ask_hermes", "response": {"status": status, "scheduling": "SILENT"}},
        ]}})

    def _clear_input(self):
        self.input_text = ""
        self.input_anchor = None
        self.finished_input = False

    async def _hand_off(self, *, turn_complete=False):
        if not self.call or not self.input_text or not (self.finished_input or turn_complete):
            return
        window = self.clock.window()
        if not window or window[0] != self.input_anchor or window[0] != self.call_floor:
            return
        if self.input_transcript(self.input_text, window) and self.delegate(self.call, window):
            self._clear_input()
            call, self.call = self.call, ""
            if not self.acknowledged:
                await self._ack(call, "working")

    async def _tool_calls(self, calls):
        for call in map(object_field, array_field(calls)[:16]):
            ident = event_id(call.get("id"))
            if call.get("name") != "ask_hermes" or not ident or ident in self.seen:
                continue
            self.seen.append(ident)
            # Bind the call to the utterance observed when it arrived. A later mic turn can't
            # satisfy this call, even if no transcription arrived for the first one.
            self.busy = True
            if self.call or self.clock.voiced_ms < 120 or self.clock.start <= self.closed_input:
                await self._ack(ident, "not_submitted")
                continue
            self.call = ident
            self.call_floor = self.clock.start
            self.acknowledged = False
            await self._hand_off()
            if self.call:
                # Gemini may wait on the tool response before it marks the turn complete.
                # A receipt can release that wait, while dispatch still needs final mic text.
                self.acknowledged = True
                await self._ack(ident, "received")

    async def _content(self, content):
        if content.get("interrupted") is True:
            self.audio.clear()
            self.busy = self.reading_result = False
            self.reply_due = 0.0
            self.call = ""
            self._clear_input()
            self.captions.reset()

        transcript = object_field(content.get("inputTranscription"))
        text = transcript.get("text")
        if (transcript and self.clock.voiced_ms >= 120
                and self.clock.start > self.closed_input and self.clock.start >= self.used_input_end):
            if self.input_anchor != self.clock.start:
                self._clear_input()
                self.input_anchor = self.clock.start
            if not self.finished_input:
                if isinstance(text, str):
                    self.input_text += text
                self.finished_input = transcript.get("finished") is True
                if len(self.input_text) > 2500:
                    self._clear_input()
                    self.input_anchor = self.clock.start
                    self.finished_input = True
            await self._hand_off()

        with_audio = False
        for part in map(object_field, array_field(object_field(content.get("modelTurn")).get("parts"))[:32]):
            inline = object_field(part.get("inlineData"))
            if inline.get("mimeType") in ("audio/pcm", "audio/pcm;rate=24000"):
                self.busy = with_audio = True
                self.reply_due = 0.0  # the reply started: it holds the queue until turnComplete
                self.output_audio(inline.get("data"))

        chunk = object_field(content.get("outputTranscription")).get("text")
        spoken = self.captions.push(chunk, with_audio) if isinstance(chunk, str) and chunk else ""
        if content.get("turnComplete") is True:
            spoken += self.captions.end()
        self.output_transcript(spoken)

        if content.get("turnComplete") is True:
            self.finish_audio()
            self.busy = self.reading_result = False
            self.reply_due = 0.0
            await self._hand_off(turn_complete=True)
            self.call = ""
            if self.input_anchor == self.clock.start:
                self.input_transcript(self.input_text, self.clock.window())
                self.closed_input = self.input_anchor
            self._clear_input()
            await self._drain_appends()

    async def receive(self, event):
        if "error" in event:
            error = object_field(event["error"])
            self.emit("session.closed", reason="allowance" if error.get("status") == "RESOURCE_EXHAUSTED"
                      else "provider_error")
            return
        if "goAway" in event:
            self.emit("session.closed")
            return
        if "setupComplete" in event:
            self.emit("session.started")
        cancel = object_field(event.get("toolCallCancellation"))
        for ident in map(event_id, array_field(cancel.get("ids"))[:32]):
            if ident:
                self.seen.append(ident)
                if ident == self.call:
                    self.call = ""
                    self._clear_input()
        content = object_field(event.get("serverContent"))
        calls = object_field(event.get("toolCall")).get("functionCalls")
        # Gemini supplies no microphone timestamps. If another speech window
        # opened before turnComplete, neither the text nor the call can be
        # attributed safely. Fence both windows until the next clean turn.
        if self.clock.previous and self.clock.previous[-1][0] > self.closed_input:
            self._clear_input()
            self.call = ""
            content = {k: v for k, v in content.items() if k != "inputTranscription"}
            for call in map(object_field, array_field(calls)[:16]):
                ident = event_id(call.get("id"))
                if ident and ident not in self.seen and call.get("name") == "ask_hermes":
                    self.seen.append(ident)
                    await self._ack(ident, "not_submitted")
        else:
            await self._tool_calls(calls)
        if content.get("turnComplete") is True and self.clock.voiced_ms >= 120:
            completed = self.clock.start
            await self._content(content)
            self.closed_input = max(self.closed_input, completed)
        else:
            await self._content(content)
