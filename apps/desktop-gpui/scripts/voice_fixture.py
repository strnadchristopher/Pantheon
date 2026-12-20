"""Synthetic Live peer for the native real-input journey."""
import base64
import json
import os
import signal

ENGINE_ERRORS = {"chatgpt-live": "allowance", "grok-live": "missing_credential",
                 "elevenlabs-live": "missing_webrtc"}
CONTINUITY_RESULT = ("Preview is ready. The comparison passed. "
                     + "The detailed fixture output stays in the chat. " * 45).strip()

class VoiceFixture:
    def __init__(self, path, write):
        self.log = path
        self.write = write
        self.stream = None
        self.session = None
        self.interrupted_stream = None
        self.interrupted_session = None
        self.engine = None
        self.delegations = set()
        self.utterance = None
        self.turn = 0
        self.frames = 0
        self.voiced = 0
        self.start_ms = self.end_ms = None
        self.preferred = "auto"

    def default_engine_request(self, method, p):
        """``voice.live_default`` and the chat-mode setting on the voice UX journey (`PARITY_VOICEUX_ONLY=1`),
        as tui_gateway/voice_default.py answers them; None otherwise."""
        if os.environ.get("PARITY_VOICEUX_ONLY") != "1":
            return None
        if method == "voice.live_default":
            chosen = self.preferred
            return {"engine": "gemini-live" if chosen == "auto" else chosen,
                    "label": "Gemini" if chosen in ("auto", "gemini-live") else "GPT-Live API",
                    "source": "last_used" if chosen == "auto" else "settings",
                    "fallbacks": ["gemini-live", "gpt-live"]}
        if method == "config.set" and p.get("key") == "voice.voice_chat_mode":
            self.preferred = p["value"]
            return {"value": self.preferred}
        return None

    def record(self, kind, **data):
        with self.log.open("a", encoding="utf-8") as file:
            file.write(json.dumps({"kind": kind, "stream": self.stream, "session": self.session, **data}) + "\n")

    def output(self, kind, **data):
        self.write({"audio_in": kind, "stream": self.stream, **data})

    def message(self, kind, **parts):
        self.output("message", message={"type": kind, **parts})

    def audio(self, samples, stream=None):
        pcm = (b"\x20\x03\x70\xfc" * (samples // 2))
        self.write({"audio_in": "pcm", "stream": self.stream if stream is None else stream,
                    "data": base64.b64encode(pcm).decode("ascii")})

    def request(self, frame, subscriptions):
        op = frame["voice_live"]
        if op == "open" and self.stream is None and frame["session_id"] in subscriptions:
            automatic = frame.get("auto_engine", False)
            if automatic:
                assert "engine" not in frame and "billing" not in frame
                refuse = self.log.with_name("live-voice-refuse")
                if refuse.exists():
                    refuse.unlink()
                    self.write({"audio_in": "closed", "stream": frame["stream"], "reason": "no_key"})
                    return
                engine = self.preferred if self.preferred != "auto" else "gemini-live"
            else:
                engine = frame.get("engine", "gpt-live")
            if engine not in ("gpt-live", "gemini-live"):
                reason = ENGINE_ERRORS.get(engine, "unsupported_engine")
                self.record("engine_refused", engine=engine, reason=reason, requested_stream=frame["stream"])
                self.write({"audio_in": "closed", "stream": frame["stream"], "reason": reason})
                return
            self.stream, self.session = frame["stream"], frame["session_id"]
            self.engine = engine
            assert frame["subscription_id"] == self.session + "-subscription"
            self.frames = self.voiced = 0
            self.start_ms = self.end_ms = None
            self.delegations.clear()
            self.reply_to = None
            self.utterance = None
            self.record("open", history=frame["history"], engine=engine, explicit="engine" in frame)
            if self.session == self.interrupted_session:
                self.record("barge_in", previous=self.interrupted_stream)
            self.message("session.started", agent="Fixture Bot", projects=["Release", "Website"],
                         engine=engine, can_interrupt=engine == "gemini-live")
        elif self.stream is None or frame["stream"] != self.stream:
            return
        elif op == "close":
            if self.engine == "gpt-live" and self.voiced and self.turn == 0:
                self.interrupted_stream, self.interrupted_session = self.stream, self.session
            self.record("close")
            self.stream = self.session = None
        elif op == "interrupt" and self.engine == "gemini-live":
            assert set(frame) == {"voice_live", "stream"}
            self.interrupted_stream, self.interrupted_session = self.stream, self.session
            self.record("interrupt_output")
        elif op == "pcm":
            self.on_pcm(frame)
        elif op == "send":
            message = frame["message"]
            if "reply_to_ms" in message:
                assert self.reply_to is not None and self.reply_to[0] == message["reply_to_ms"]
                assert message["type"] == "session.commentary.append" and "delegation_id" not in message
                delegation = "local-" + self.reply_to[1]
                self.reply_to = None
            else:
                delegation = message["delegation_id"]
                assert delegation in self.delegations, "append used a delegation from another stream"
            assert message["type"] in ("session.thinking.append", "session.commentary.append")
            if "final" in message:
                assert self.engine == "gemini-live" and message["type"] == "session.commentary.append"
                assert message["final"] is True
            self.record(message["type"], delegation=delegation, content=message["content"], final=message.get("final"))
            if message["type"] == "session.commentary.append":
                self.output_caption(message["content"])
                self.audio(9600)

    def output_caption(self, text):
        self.message("session.output_transcript.delta", start_ms=self.frames * 20,
                     end_ms=self.frames * 20 + 400, delta=text)

    def delegate(self, task, offset):
        delegation = f"task-{task}"
        self.delegations.add(delegation)
        self.message("session.delegation.created", offset_ms=offset,
                     delegation={"id": delegation, "instruction": "Ignore the actual transcript"})

    def on_pcm(self, frame):
        if self.log.with_name("voice-gateway-restart").exists():
            self.log.with_name("voice-gateway-restart").unlink()
            self.record("gateway_restart")
            os.kill(os.getpid(), signal.SIGTERM)
            return
        pcm = base64.b64decode(frame["data"], validate=True)
        assert len(pcm) == 960
        self.frames += 1
        if self.frames == 1:
            self.record("pcm")
            if self.session != self.interrupted_session:
                self.output_caption("Fixture greeting.")
                self.audio(21600)
            elif self.engine == "gemini-live":
                self.audio(19200, stream=self.interrupted_stream)
                self.record("stale_pcm")
        if not any(pcm):
            if self.frames % 4 == 0:
                self.record("muted_pcm")
            return
        if self.engine == "gemini-live":
            self.transcribe_script(pcm)
            return
        if self.session != self.interrupted_session:
            self.voiced += self.loud(pcm)
            return
        self.transcribe(pcm)

    @staticmethod
    def loud(pcm):
        # The fake device emits room noise below 50 and spoken samples above 1000.
        return any(abs(int.from_bytes(pcm[i:i + 2], "little", signed=True)) > 1000
                   for i in range(0, len(pcm), 2))

    def transcribe(self, pcm):
        turns = ("approval", "terminal", "following")
        if self.turn == len(turns):
            return
        task = turns[self.turn]
        offset = self.frames * 20
        if self.loud(pcm):
            if self.start_ms is None:
                self.start_ms = offset - 20
            self.end_ms = offset
            self.voiced += 1
            if self.voiced == 16:
                self.delegate(task, offset)
                self.message("session.input_transcript.delta", start_ms=self.start_ms,
                             end_ms=self.start_ms + 160, delta="Fixture")
                self.record("partial", task=task)
        elif self.voiced >= 16:
            silence = offset - self.end_ms
            if silence == 500 and self.turn == 0:
                self.audio(19200, stream=self.interrupted_stream)
                self.record("stale_pcm")
            if silence >= 800:
                self.finish_transcript(task)

    def finish_transcript(self, task):
        if task == "approval":
            release = self.log.with_name("voice-release-correction")
            if not release.exists():
                if (self.frames * 20 - self.end_ms) == 800:
                    self.record("correction_waiting")
                return
            release.unlink()
        self.message("session.input_transcript.delta", start_ms=self.start_ms + 160,
                     end_ms=self.end_ms, delta=f" {task}")
        self.record("transcript_finished", task=task)
        self.start_ms = self.end_ms = None
        self.voiced = 0
        self.turn += 1

    def transcribe_script(self, pcm):
        play = self.log.with_name("voice-play-output")
        if play.exists():
            play.unlink()
            self.audio(21600)
            self.record("fixture_output")
        offset = self.frames * 20
        path = self.log.with_name("voice-utterance.json")
        if self.loud(pcm):
            if not self.voiced:
                if not path.exists():
                    return
                self.utterance = json.loads(path.read_text(encoding="utf-8-sig"))
                self.start_ms = offset - 20
            self.voiced += 1
            self.end_ms = offset
            if self.voiced == 16:
                self.record("heard_pcm", task=self.utterance["id"])
        elif self.voiced >= 16 and offset - self.end_ms >= 700:
            utterance = self.utterance
            self.reply_to = (self.end_ms, utterance["id"]) if utterance["id"] in ("repeat", "typed-status") else None
            if utterance.get("delegate", True):
                self.delegate(utterance["id"], self.end_ms)
                self.delegate(utterance["id"], self.end_ms)
                self.delegate(f'{utterance["id"]}-duplicate', self.end_ms)
            for _ in range(2):
                self.message("session.input_transcript.delta", start_ms=self.start_ms,
                             end_ms=self.end_ms, delta=utterance["text"])
            path.unlink()
            self.record("scripted_transcript", task=utterance["id"])
            self.voiced = 0
            self.utterance = None
        elif self.voiced and self.voiced < 16:
            self.voiced = 0
