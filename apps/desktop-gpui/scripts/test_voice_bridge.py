"""The bridge's voice relay: bounded, scoped, cleaned up. Fake sockets only (no Hermes, no network)."""
import asyncio
import base64
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gateway_bridge import AUDIO_PATHS, AUDIO_QUERY, AUDIO_STREAMS, AudioStreams, _DeflateCodec, audio_frame, receive_gateway, send_gateway_frame
from voice_fixture import VoiceFixture


class Output:
    def __init__(self):
        self.frames = []

    def send(self, frame):
        self.frames.append(frame)


class FakeSocket:
    def __init__(self, replies, hold=False):
        self.replies = list(replies)
        self.sent = []
        self.closed = False
        self.hold = hold
        self.release = asyncio.Event()

    async def send(self, item):
        self.sent.append(item)

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self.replies:
            await asyncio.sleep(0)
            return self.replies.pop(0)
        if self.hold:
            await self.release.wait()
        raise StopAsyncIteration

    async def close(self):
        self.closed = True


def run(coro):
    return asyncio.run(coro)


class AudioRelayTests(unittest.TestCase):
    def test_transcribe_stream_relays_pcm_and_control_and_reports_messages(self):
        async def scenario():
            out = Output()
            socket = FakeSocket([json.dumps({"type": "partial", "text": "read"}),
                                 json.dumps({"type": "final", "transcript": "read my notes", "provider": "x"})],
                                hold=True)
            dials = []

            async def dial(kind):
                dials.append(kind)
                return socket

            hub = AudioStreams(endpoint=None, output=out, dial=dial)
            await hub.handle({"audio": "open", "stream": 1, "socket": "transcribe"})
            await hub.handle({"audio": "send", "stream": 1, "message": {"sample_rate": 16000}})
            await hub.handle({"audio": "pcm", "stream": 1, "data": base64.b64encode(b"\x01\x00\x02\x00").decode()})
            await hub.handle({"audio": "send", "stream": 1, "message": {"eos": True}})
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertEqual(dials, ["transcribe"])
            self.assertEqual(socket.sent, ['{"sample_rate":16000}', b"\x01\x00\x02\x00", '{"eos":true}'])
            kinds = [f["message"]["type"] for f in out.frames if f.get("audio_in") == "message"]
            self.assertEqual(kinds, ["partial", "final"])
            socket.release.set()
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertEqual(out.frames[-1], {"audio_in": "closed", "stream": 1, "reason": "closed"})
            self.assertTrue(socket.closed)
            self.assertNotIn(1, hub.streams)
        run(scenario())

    def test_speech_pcm_is_base64_and_client_close_cancels_quietly(self):
        async def scenario():
            out = Output()
            socket = FakeSocket([json.dumps({"type": "start", "sample_rate": 24000}), b"\x10\x00"], hold=True)

            async def dial(kind):
                return socket

            hub = AudioStreams(endpoint=None, output=out, dial=dial)
            await hub.handle({"audio": "open", "stream": 2, "socket": "speak"})
            for _ in range(20):
                await asyncio.sleep(0)
            pcm = [f for f in out.frames if f.get("audio_in") == "pcm"]
            self.assertEqual(base64.b64decode(pcm[0]["data"]), b"\x10\x00")
            await hub.handle({"audio": "close", "stream": 2})
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertTrue(socket.closed)
            # A client-initiated close is not reported back as a failure.
            self.assertFalse(any(f.get("audio_in") == "closed" for f in out.frames))
        run(scenario())

    def test_refusals_bounds_and_failures_are_categories_only(self):
        async def scenario():
            out = Output()

            async def failing(kind):
                raise RuntimeError("secret detail /home/user/.hermes token=abc")

            hub = AudioStreams(endpoint=None, output=out, dial=failing)
            await hub.handle({"audio": "open", "stream": 3, "socket": "bogus"})
            await hub.handle({"audio": "open", "stream": True, "socket": "speak"})
            await hub.handle({"audio": "open", "stream": 4, "socket": "speak"})
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertEqual(out.frames[0], {"audio_in": "closed", "stream": 3, "reason": "refused"})
            self.assertEqual(out.frames[-1], {"audio_in": "closed", "stream": 4, "reason": "stream_failed"})
            self.assertNotIn("secret", json.dumps(out.frames))

            held = FakeSocket([], hold=True)

            async def hold(kind):
                return held

            hub = AudioStreams(endpoint=None, output=Output(), dial=hold)
            for stream in range(AUDIO_STREAMS + 1):
                await hub.handle({"audio": "open", "stream": stream, "socket": "speak"})
            self.assertEqual(len(hub.streams), AUDIO_STREAMS)
            self.assertEqual(hub.output.frames[-1]["reason"], "refused")
            hub.cancel_all()
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertEqual(hub.streams, {})
        run(scenario())

    def test_dictation_live_words_ride_the_preview_transcribe_stream(self):
        # Display-only partials: the same route, asked for ?mode=preview; nothing else changes.
        self.assertEqual(AUDIO_PATHS["transcribe_preview"], AUDIO_PATHS["transcribe"])
        self.assertEqual(AUDIO_QUERY, {"transcribe_preview": {"mode": "preview"}})

        async def scenario():
            out = Output()
            socket = FakeSocket([json.dumps({"type": "partial", "text": "buy"})], hold=True)
            dials = []

            async def dial(kind):
                dials.append(kind)
                return socket

            hub = AudioStreams(endpoint=None, output=out, dial=dial)
            await hub.handle({"audio": "open", "stream": 1 << 40, "socket": "transcribe_preview"})
            await hub.handle({"audio": "send", "stream": 1 << 40, "message": {"sample_rate": 16000}})
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertEqual(dials, ["transcribe_preview"])
            self.assertEqual(out.frames, [{"audio_in": "message", "stream": 1 << 40,
                                           "message": {"type": "partial", "text": "buy"}}])
            await hub.handle({"audio": "close", "stream": 1 << 40})
            for _ in range(20):
                await asyncio.sleep(0)
            self.assertTrue(socket.closed)
            self.assertEqual(len(out.frames), 1)
        run(scenario())

    def test_only_audio_frames_are_intercepted(self):
        self.assertIsNone(audio_frame(b'{"jsonrpc":"2.0","method":"prompt.submit","params":{"text":"\\"audio\\""}}\n'))
        self.assertIsNone(audio_frame(b'{"jsonrpc":"2.0","audio":"open"}\n'))
        self.assertEqual(audio_frame(b'{"audio":"close","stream":1}\n'), {"audio": "close", "stream": 1})


class NativeLiveFixtureTests(unittest.TestCase):
    def test_native_live_fields_cross_the_local_bridge_unchanged(self):
        async def scenario():
            outgoing = [
                {"voice_live": "open", "stream": 7, "session_id": "chat",
                 "subscription_id": "subscription", "history": [], "engine": "gemini-live"},
                {"voice_live": "pcm", "stream": 7, "data": base64.b64encode(bytes(960)).decode()},
                {"voice_live": "interrupt", "stream": 7},
                {"voice_live": "send", "stream": 7, "message": {"type": "session.commentary.append",
                                                                 "delegation_id": "work", "content": "Ready.", "final": True}},
            ]
            incoming = [
                {"audio_in": "message", "stream": 7, "message": {"type": "session.started",
                                                                    "engine": "gemini-live", "can_interrupt": True}},
                {"audio_in": "closed", "stream": 7, "reason": "missing_credential"},
            ]
            encoder, decoder = _DeflateCodec(), _DeflateCodec()
            socket = FakeSocket([encoder.encode(json.dumps(frame)) for frame in incoming])
            codec = _DeflateCodec()
            for frame in outgoing:
                await send_gateway_frame(socket, (json.dumps(frame) + "\n").encode(), codec)
            self.assertEqual([json.loads(decoder.decode(frame)) for frame in socket.sent], outgoing)

            class WireOutput:
                frames = []

                def send_text(self, line):
                    self.frames.append(json.loads(line))

            class Stats:
                def observe(self, _frame):
                    pass

            output = WireOutput()
            await receive_gateway(socket, output, Stats(), codec)
            self.assertEqual(output.frames, incoming)

        run(scenario())

    def test_explicit_engine_refusals_never_start_a_default_stream(self):
        with tempfile.TemporaryDirectory() as directory:
            output = []
            fixture = VoiceFixture(Path(directory) / "voice-events.jsonl", output.append)
            frame = {"voice_live": "open", "session_id": "chat",
                     "subscription_id": "chat-subscription", "history": []}
            for stream, engine, reason in (
                (1, "chatgpt-live", "allowance"),
                (2, "grok-live", "missing_credential"),
                (3, "elevenlabs-live", "missing_webrtc"),
                (4, "other", "unsupported_engine"),
            ):
                fixture.request(dict(frame, stream=stream, engine=engine), {"chat"})
                self.assertEqual(output, [{"audio_in": "closed", "stream": stream, "reason": reason}])
                self.assertIsNone(fixture.stream)
                output.clear()
            fixture.request(dict(frame, stream=5), {"chat"})
            self.assertEqual(output[-1]["message"]["engine"], "gpt-live")
            self.assertFalse(output[-1]["message"]["can_interrupt"])
            fixture.request({"voice_live": "close", "stream": 5}, {"chat"})
            fixture.request(dict(frame, stream=6, engine="gemini-live"), {"chat"})
            self.assertEqual(output[-1]["message"]["engine"], "gemini-live")
            self.assertTrue(output[-1]["message"]["can_interrupt"])
            fixture.request({"voice_live": "interrupt", "stream": 6}, {"chat"})
            self.assertEqual(fixture.stream, 6)
            self.assertIn('"kind": "interrupt_output"', fixture.log.read_text())

    def test_selected_fixture_routes_normalized_pcm_events_on_the_current_stream(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "voice-events.jsonl"
            output = []
            fixture = VoiceFixture(log, output.append)
            attached = {"chat"}
            frame = {"voice_live": "open", "session_id": "chat", "engine": "gemini-live",
                     "subscription_id": "chat-subscription", "history": []}
            fixture.request(dict(frame, stream=1), attached)
            fixture.request({"voice_live": "interrupt", "stream": 1}, attached)
            fixture.request({"voice_live": "close", "stream": 1}, attached)
            fixture.request(dict(frame, stream=2), attached)
            log.with_name("voice-utterance.json").write_text(
                json.dumps({"id": "repeat", "text": "Repeat the result."}), encoding="utf-8")
            for sample in [b"\x00\x20"] * 20 + [b"\x0a\x00"] * 35:
                fixture.request({"voice_live": "pcm", "stream": 2,
                                 "data": base64.b64encode(sample * 480).decode()}, attached)
            events = [entry["message"] for entry in output if entry["audio_in"] == "message" and entry["stream"] == 2]
            tasks = [event for event in events if event["type"] == "session.delegation.created"]
            self.assertEqual([task["delegation"]["id"] for task in tasks],
                             ["task-repeat", "task-repeat", "task-repeat-duplicate"])
            self.assertEqual([event["delta"] for event in events if event["type"] == "session.input_transcript.delta"],
                             ["Repeat the result."] * 2)
            self.assertTrue(any(entry["stream"] == 1 and entry["audio_in"] == "pcm" for entry in output))
            fixture.request({"voice_live": "send", "stream": 2, "message": {
                "type": "session.commentary.append", "delegation_id": "task-repeat",
                "content": "The result is ready.", "final": True,
            }}, attached)
            self.assertEqual(output[-2]["message"]["delta"], "The result is ready.")
            self.assertEqual(output[-1]["stream"], 2)

    def test_socket_restart_late_audio_and_delayed_correction_keep_their_timelines(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "voice-events.jsonl"
            output = []
            fixture = VoiceFixture(log, output.append)
            quiet = bytes([10, 0]) * 480
            loud = bytes([0, 32]) * 480

            def pcm(data, stream):
                fixture.request({"voice_live": "pcm", "stream": stream,
                                 "data": base64.b64encode(data).decode()}, {"chat"})

            fixture.request({"voice_live": "open", "stream": 1, "session_id": "chat",
                             "subscription_id": "chat-subscription", "history": []}, {"chat"})
            pcm(quiet, 1)
            pcm(loud, 1)
            fixture.request({"voice_live": "close", "stream": 1}, {"chat"})
            fixture.request({"voice_live": "open", "stream": 2, "session_id": "chat",
                             "subscription_id": "chat-subscription", "history": []}, {"chat"})
            for _ in range(20):
                pcm(loud, 2)
            for _ in range(50):
                pcm(quiet, 2)
            messages = [frame["message"] for frame in output if frame["audio_in"] == "message"]
            transcripts = [event for event in messages if event["type"] == "session.input_transcript.delta"]
            self.assertEqual([event["delta"] for event in transcripts], ["Fixture"])
            self.assertTrue(any(frame["audio_in"] == "pcm" and frame["stream"] == 1
                                for frame in output[3:]))
            log.with_name("voice-release-correction").touch()
            pcm(quiet, 2)
            transcript = output[-1]["message"]
            self.assertEqual(transcript["delta"], " approval")
            self.assertEqual(transcript["start_ms"], transcripts[0]["end_ms"])
            self.assertEqual(transcript["end_ms"], 400)
            self.assertEqual(output[-1]["stream"], 2)
            for task in ("terminal", "following"):
                for _ in range(20):
                    pcm(loud, 2)
                for _ in range(40):
                    pcm(quiet, 2)
                self.assertEqual(output[-1]["message"]["delta"], f" {task}")


if __name__ == "__main__":
    unittest.main()
