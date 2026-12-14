"""Settings → Voice reads the profile's STT rows and writes one pick, both scoped to the connected owner."""
import base64
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gateway_bridge import transcription_refusal
from voiceux_fixture import VoiceUxLane
from workflow_routes import workflow_request


class VoiceSettingsRoutes(unittest.TestCase):
    def test_stt_rows_are_read_for_the_bound_profile_only(self):
        frame = {"http_get": "/api/tools/toolsets/stt/config", "params": {"profile": "other"}}
        self.assertEqual(workflow_request(frame, "my home"),
                         ("GET", "/api/tools/toolsets/stt/config?profile=my+home", None))

    def test_a_pick_is_a_put_carrying_only_the_provider(self):
        frame = {"http_put": "/api/tools/toolsets/stt/provider", "params": {"provider": "Gemini Transcribe 1"}}
        method, path, body = workflow_request(frame, "work")
        self.assertEqual((method, path), ("PUT", "/api/tools/toolsets/stt/provider?profile=work"))
        self.assertEqual(json.loads(body), {"provider": "Gemini Transcribe 1"})

    def test_no_other_write_rides_the_put(self):
        for frame in ({"http_put": "/api/tools/toolsets/web/provider", "params": {"provider": "x"}},
                      {"http_put": "/api/tools/toolsets/stt/provider", "params": {"provider": "x", "profile": "other"}},
                      {"http_put": "/api/tools/toolsets/stt/provider", "params": {"provider": 3}},
                      {"http_put": "/api/tools/toolsets/stt/env", "params": {"provider": "x"}},
                      {"http_get": "/api/tools/toolsets/web/config", "params": {}}):
            with self.assertRaises(ValueError, msg=frame):
                workflow_request(frame, "owner")


class TranscriptionRefusal(unittest.TestCase):
    def test_a_refused_upload_keeps_one_short_printable_line(self):
        body = json.dumps({"detail": "Groq rejected\n  the key.\x07 Check GROQ_API_KEY"}).encode()
        self.assertEqual(transcription_refusal(body), "Groq rejected the key. Check GROQ_API_KEY")
        self.assertEqual(len(transcription_refusal(json.dumps({"detail": "x" * 900}).encode())), 200)

    def test_anything_else_carries_no_reason(self):
        for body in (b"not json", b"[]", json.dumps({"detail": [{"loc": "x"}]}).encode(),
                     json.dumps({"detail": "   "}).encode(), b"{" + b" " * 20000 + b"}"):
            self.assertIsNone(transcription_refusal(body), body[:40])


class SyntheticSttRows(unittest.TestCase):
    def test_unset_marks_no_row_and_a_pick_marks_exactly_one(self):
        lane = VoiceUxLane()
        config = lane.http_get("/api/tools/toolsets/stt/config", {})
        self.assertEqual(config["stt_auto_provider"], "local")
        self.assertFalse(any(row["is_active"] for row in config["providers"]))
        self.assertTrue(lane.http_put("/api/tools/toolsets/stt/provider", {"provider": "Gemini Transcribe 1"})["ok"])
        config = lane.http_get("/api/tools/toolsets/stt/config", {})
        self.assertEqual([row["name"] for row in config["providers"] if row["is_active"]], ["Gemini Transcribe 1"])
        self.assertIsNone(config["stt_auto_provider"])


class SyntheticLiveWords(unittest.TestCase):
    def test_partials_grow_with_the_take_and_close_cancels(self):
        lane = VoiceUxLane()
        second = base64.b64encode(b"\0" * 16_000).decode()
        self.assertEqual(lane.audio({"audio": "open", "stream": 9, "socket": "transcribe"}),
                         [{"audio_in": "closed", "stream": 9, "reason": "refused"}])
        self.assertEqual(lane.audio({"audio": "open", "stream": 7, "socket": "transcribe_preview"}), [])
        self.assertEqual(lane.audio({"audio": "send", "stream": 7, "message": {"sample_rate": 16000}}), [])
        words = [frame["message"]["text"] for _ in range(4)
                 for frame in lane.audio({"audio": "pcm", "stream": 7, "data": second})]
        self.assertEqual(words, ["Synthetic", "Synthetic dictated", "Synthetic dictated text"])
        self.assertEqual(lane.audio({"audio": "close", "stream": 7}), [])
        self.assertEqual(lane.audio({"audio": "pcm", "stream": 7, "data": second}), [])


if __name__ == "__main__":
    unittest.main()
