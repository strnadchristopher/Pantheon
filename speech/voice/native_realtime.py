"""Native ElevenLabs and Grok streaming.

Wire adapted from Hermes Desktop's realtime-socket-live.ts, realtime-socket-vendors.ts
and realtime-socket-tool-calls.ts in the v1.0.3 intake.
"""

from __future__ import annotations

import base64
import json
import re
from time import monotonic
from collections import deque
from dataclasses import dataclass

from speech.voice import elevenlabs_live, grok_live
from speech.voice.live_auth import LiveOriginError
from speech.voice.native_vendor import (NativeVendor, array_field, drop_stale_progress, event_id, object_field,
                                        pcm16_at_16khz)

_ELEVENLABS = "elevenlabs-live"
_MAX_ITEMS = 16


@dataclass
class Utterance:
    start: int | None
    end: int | None = None
    window: tuple[int, int] | None = None
    transcript: bool = False
    sealed: bool = False
    call: str = ""


def _timestamp(value):
    return value if type(value) is int and 0 <= value <= 2**53 - 1 else None


def _item(role, text):
    return {"type": "conversation.item.create", "item": {
        "type": "message", "role": role, "content": [{"type": "input_text", "text": text}],
    }}


def _operator_note(text):
    return "<system>" + re.sub(r"<(/?)system>", lambda match: f"<{match[1]}system\u200b>", text, flags=re.IGNORECASE) + "</system>"


class RealtimeVoice(NativeVendor):
    can_interrupt = True

    @classmethod
    async def connect(cls, engine, grant, dial):
        eleven = engine == _ELEVENLABS
        url = elevenlabs_live.REALTIME_WS_URL if eleven else grok_live.realtime_ws_url(grant["model"])
        if grant["url"] != url:
            raise LiveOriginError("Realtime WebSocket endpoint refused")
        token = grant["token"]
        protocols = ["realtime", f"openai-insecure-api-key.{token}"] if eleven else [f"xai-client-secret.{token}"]
        socket = await dial(url, subprotocols=protocols)
        return cls(socket, grant["session_update"], eleven=eleven)

    def __init__(self, socket, setup, *, eleven):
        super().__init__(socket, setup)
        self.eleven = eleven
        self.utterances: dict[str, Utterance] = {}
        self.current_item = ""
        self.pending: dict[str, tuple[str, dict]] = {}
        self.seen_calls: deque[str] = deque(maxlen=128)
        self.response_items: dict[str, Utterance | None] = {}
        self.active_response = ""
        self.response_deadline = 0.0
        self.interrupted: deque[str] = deque(maxlen=32)
        self.ignore_output = False
        self.cancelling_next = False
        self.appends: deque[dict] = deque()
        self.user_speaking = False
        self.idle_audio = 45 if eleven else None

    async def microphone(self, pcm, encoded):
        if not self.eleven:
            encoded = base64.b64encode(pcm16_at_16khz(pcm)).decode("ascii")
        await self.transmit({"type": "input_audio_buffer.append", "audio": encoded})
        if self.appends:
            await self._drain_appends()

    async def keepalive(self):
        await self.transmit({"type": "input_audio_buffer.append", "audio": ""})

    async def interrupt(self):
        self.audio.clear()
        self.ignore_output = True
        if self.active_response:
            self.interrupted.append(self.active_response)
        elif self.response_deadline > monotonic():
            self.cancelling_next = True
        # Drop old playback; retain the delegation so a later agent result can still arrive.
        self.appends.clear()
        if self.active_response or self.response_deadline > monotonic():
            await self.transmit({"type": "response.cancel"})

    async def append(self, event):
        if event.get("final"):
            drop_stale_progress(self.appends)
        if self.user_speaking or self.active_response or self.response_deadline > monotonic():
            if len(self.appends) == 32:
                raise RuntimeError("Voice output backlog")
            self.appends.append(event)
            return
        await self._deliver(event)

    async def _deliver(self, event):
        content = event["content"]
        if event["type"] == "session.thinking.append":
            text = f"[Task status] {content}"
            await self.transmit(_item("user", _operator_note(text)) if self.eleven else _item("system", text))
            return
        self.response_deadline = monotonic() + 3
        if self.eleven:
            text = _operator_note(f"Say this to the user now, word for word, then stop: {content}")
            await self.transmit(_item("user", text), {"type": "response.create"})
        else:
            await self.transmit({"type": "conversation.item.create", "item": {
                "type": "force_message", "role": "assistant", "interruptible": True,
                "content": [{"type": "output_text", "text": content}],
            }})

    async def _drain_appends(self):
        while self.appends and not (self.user_speaking or self.active_response or self.response_deadline > monotonic()):
            await self._deliver(self.appends.popleft())

    async def _settle_call(self, item, status, utterance):
        call = event_id(item.get("call_id"))
        if not call or call in self.seen_calls:
            return
        self.seen_calls.append(call)
        stashed = self.pending.pop(call, None)
        name = item.get("name") or (stashed[1].get("name") if stashed else None)
        if status != "completed" or name != "ask_hermes":
            return
        if utterance is not None and utterance.end is not None and not utterance.call:
            utterance.call = call
            if utterance.transcript:
                await self._handoff(utterance)
        else:
            await self._receipt(call, False)

    async def _receipt(self, call, accepted):
        await self.transmit({"type": "conversation.item.create", "item": {
            "type": "function_call_output", "call_id": call,
            "output": json.dumps({"status": "working" if accepted else "not_submitted"}),
        }})

    async def _handoff(self, utterance):
        if utterance.sealed:
            return
        utterance.sealed = True
        accepted = (utterance.transcript and utterance.window is not None
                    and self.delegate(utterance.call, utterance.window))
        await self._receipt(utterance.call, accepted)

    def _speech_event(self, event, kind):
        item = event_id(event.get("item_id")) or self.current_item or "current"
        if kind == "input_audio_buffer.speech_started":
            self.current_item = event_id(event.get("item_id")) or "current"
            self.user_speaking = True
            self.utterances[self.current_item] = Utterance(_timestamp(event.get("audio_start_ms")))
            if len(self.utterances) > _MAX_ITEMS:
                del self.utterances[next(iter(self.utterances))]
        else:
            self.user_speaking = False
            utterance = self.utterances.get(item)
            if utterance is not None:
                utterance.end = _timestamp(event.get("audio_end_ms"))
                if utterance.end is None:
                    utterance.end = self.clock.now
                utterance.window = self.clock.window(utterance.start, utterance.end)

    async def _transcription(self, event):
        item = event_id(event.get("item_id"))
        utterance = self.utterances.get(item) or self.utterances.get("current")
        if not utterance or utterance.sealed or utterance.transcript or event.get("status") == "in_progress":
            return
        # Some compatible servers omit the ID on their VAD events. Bind it once on the transcript.
        if item and item not in self.utterances:
            self.utterances[item] = self.utterances.pop("current")
            if self.current_item == "current":
                self.current_item = item
        utterance.transcript = self.input_transcript(event.get("transcript"), utterance.window)
        if utterance.call:
            await self._handoff(utterance)

    async def _response_done(self, event):
        response = object_field(event.get("response"))
        response_id = event_id(response.get("id"))
        utterance = self.response_items.pop(response_id, self.utterances.get(self.current_item))
        status = response.get("status") if response_id not in self.interrupted else "cancelled"
        for item in map(object_field, array_field(response.get("output"))[:_MAX_ITEMS]):
            if item.get("type") == "function_call":
                item_status = item.get("status", status) if status == "completed" else status
                await self._settle_call(item, item_status, utterance)
        for pending_id, item in list(self.pending.values()):
            if pending_id == response_id:
                await self._settle_call(item, status, utterance)
        if self.active_response == response_id or not self.active_response:
            if not self.ignore_output:
                self.finish_audio()
            self.active_response = ""
            self.response_deadline = 0.0
            self.cancelling_next = False
            await self._drain_appends()

    def _configured(self, _event):
        self.emit("session.started")

    def _response_created(self, event):
        self.active_response = event_id(object_field(event.get("response")).get("id"))
        self.response_deadline = 0.0
        if self.cancelling_next and self.active_response:
            self.interrupted.append(self.active_response)
        self.ignore_output = self.cancelling_next
        self.cancelling_next = False
        self.response_items[self.active_response] = self.utterances.get(self.current_item)
        if len(self.response_items) > _MAX_ITEMS:
            del self.response_items[next(iter(self.response_items))]

    def _arguments_done(self, event):
        call = event_id(event.get("call_id"))
        if call and call not in self.seen_calls and len(self.pending) < _MAX_ITEMS:
            response_id = event_id(event.get("response_id"))
            self.pending[call] = (response_id, {"call_id": call, "name": event.get("name")})

    async def _item_done(self, event):
        item = object_field(event.get("item"))
        if item.get("type") != "function_call":
            return
        response_id = event_id(event.get("response_id"))
        stashed = self.pending.get(event_id(item.get("call_id")))
        if stashed:
            response_id = response_id or stashed[0]
            item = {**stashed[1], **item}
        status = item.get("status") if response_id not in self.interrupted else "cancelled"
        if status:
            utterance = self.response_items.get(response_id, self.utterances.get(self.current_item))
            await self._settle_call(item, status, utterance)

    def _allow_output(self, event):
        return not self.ignore_output and event_id(event.get("response_id")) not in self.interrupted

    def _audio_delta(self, event):
        if self._allow_output(event):
            self.output_audio(event.get("delta"))

    def _audio_transcript(self, event):
        if self._allow_output(event):
            self.output_transcript(event.get("delta"))

    def _error(self, event):
        code = object_field(event.get("error")).get("code")
        if self.ignore_output and code == "response_cancel_not_active":
            return
        if code in ("rate_limit_exceeded", "insufficient_quota"):
            self.emit("session.closed", reason="allowance")
        else:
            self.emit("error")

    _SYNC_EVENTS = {
        "session.updated": _configured,
        "response.created": _response_created,
        "response.function_call_arguments.done": _arguments_done,
        "response.audio.delta": _audio_delta,
        "response.output_audio.delta": _audio_delta,
        "response.audio_transcript.delta": _audio_transcript,
        "response.output_audio_transcript.delta": _audio_transcript,
        "error": _error,
    }

    _ASYNC_EVENTS = {
        "conversation.item.input_audio_transcription.completed": _transcription,
        "response.done": _response_done,
        "response.output_item.done": _item_done,
    }

    async def receive(self, event):
        kind = event.get("type")
        if not isinstance(kind, str):
            return
        if handler := self._SYNC_EVENTS.get(kind):
            handler(self, event)
        elif handler_async := self._ASYNC_EVENTS.get(kind):
            await handler_async(self, event)
        elif kind in ("input_audio_buffer.speech_started", "input_audio_buffer.speech_stopped"):
            self._speech_event(event, kind)
