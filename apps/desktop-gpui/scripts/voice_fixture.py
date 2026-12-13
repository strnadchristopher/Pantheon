"""Synthetic Live peer for the native real-input journey."""
import base64
import json
import os
import signal


class VoiceFixture:
    def __init__(self, path, write):
        self.log = path
        self.write = write
        self.stream = None
        self.session = None
        self.interrupted_stream = None
        self.interrupted_session = None
        self.turn = 0
        self.frames = 0
        self.voiced = 0
        self.start_ms = self.end_ms = None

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
            self.stream, self.session = frame["stream"], frame["session_id"]
            assert frame["subscription_id"] == self.session + "-subscription"
            self.frames = self.voiced = 0
            self.start_ms = self.end_ms = None
            self.record("open", history=frame["history"])
            if self.session == self.interrupted_session:
                self.record("barge_in", previous=self.interrupted_stream)
            self.message("session.started", agent="Fixture Bot", projects=["Release", "Website"])
        elif self.stream is None or frame["stream"] != self.stream:
            return
        elif op == "close":
            if self.voiced and self.turn == 0:
                self.interrupted_stream, self.interrupted_session = self.stream, self.session
            self.record("close")
            self.stream = self.session = None
        elif op == "pcm":
            self.on_pcm(frame)
        elif op == "send":
            message = frame["message"]
            self.record(message["type"], delegation=message["delegation_id"], content=message["content"])
            if message["type"] == "session.commentary.append":
                self.audio(9600)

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
                self.audio(21600)
        if not any(pcm):
            if self.frames % 4 == 0:
                self.record("muted_pcm")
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
                self.message("session.delegation.created", offset_ms=offset, delegation={"id": f"task-{task}"})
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
