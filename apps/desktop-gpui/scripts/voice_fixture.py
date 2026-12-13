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
        self.frames = 0
        self.voiced = 0

    def record(self, kind, **data):
        with self.log.open("a", encoding="utf-8") as file:
            file.write(json.dumps({"kind": kind, "stream": self.stream, "session": self.session, **data}) + "\n")

    def output(self, kind, **data):
        self.write({"audio_in": kind, "stream": self.stream, **data})

    def message(self, kind, **parts):
        self.output("message", message={"type": kind, **parts})

    def audio(self, samples):
        pcm = (b"\x20\x03\x70\xfc" * (samples // 2))
        self.output("pcm", data=base64.b64encode(pcm).decode("ascii"))

    def request(self, frame, subscriptions):
        op = frame["voice_live"]
        if op == "open" and self.stream is None and frame["session_id"] in subscriptions:
            self.stream, self.session = frame["stream"], frame["session_id"]
            self.frames = self.voiced = 0
            self.record("open", history=frame["history"])
            self.message("session.started", agent="Fixture Bot", projects=["Release", "Website"])
        elif self.stream is None or frame["stream"] != self.stream:
            return
        elif op == "close":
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
            self.audio(21600)
        if not any(pcm):
            if self.frames % 4 == 0:
                self.record("muted_pcm")
            return
        # The fake device emits room noise below 50 and spoken samples above 1000.
        if not any(abs(int.from_bytes(pcm[i:i + 2], "little", signed=True)) > 1000
                   for i in range(0, len(pcm), 2)):
            return
        self.voiced += 1
        if self.voiced == 11:
            self.record("barge_in")
            self.audio(19200)  # Old audio already in transit at the interruption.
        elif self.voiced == 20:
            self.message("session.delegation.created", offset_ms=1100, delegation={"id": "task-approval"})
            # Fragments can reach the client after delegation metadata.
            self.message("session.input_transcript.delta", start_ms=400, end_ms=700, delta="Fixture")
            self.message("session.input_transcript.delta", start_ms=710, end_ms=1030, delta=" approval")
