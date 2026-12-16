"""Synthetic Settings → Voice speech-to-text rows for the native fixture.

Answers ``GET /api/tools/toolsets/stt/config`` with the shape the real router returns (built-in rows,
one plugin row, readiness per row) and ``PUT /api/tools/toolsets/stt/provider`` by marking the picked
row active, as ``apply_provider_selection`` would. Nothing reads a real profile or key.
"""
import base64
import copy

STT_ROWS = [
    {"name": "Local Whisper", "badge": "★ recommended · free", "tag": "faster-whisper on-device, no API key",
     "env_vars": [], "post_setup": "faster_whisper", "status": "ready", "stt_provider": "local"},
    {"name": "Nous Subscription", "badge": "subscription", "tag": "Managed OpenAI transcription billed to your subscription",
     "env_vars": [], "requires_nous_auth": True, "managed_nous_feature": "stt", "status": "needs_auth",
     "auth_detail": "signed_out", "stt_provider": "openai"},
    {"name": "OpenAI Whisper", "badge": "paid", "tag": "whisper-1, gpt-4o-transcribe, gpt-transcribe",
     "env_vars": [{"key": "VOICE_TOOLS_OPENAI_KEY", "prompt": "OpenAI API key", "is_set": False}],
     "status": "needs_keys", "stt_provider": "openai"},
    {"name": "Groq Whisper", "badge": "free tier", "tag": "whisper-large-v3-turbo, whisper-large-v3 — very fast",
     "env_vars": [{"key": "GROQ_API_KEY", "prompt": "Groq API key", "is_set": False}],
     "status": "needs_keys", "stt_provider": "groq"},
    {"name": "Gemini Transcribe 1", "badge": "free tier",
     "tag": "gemini-transcribe-1 — 93 languages, smart mode drops filler words",
     "env_vars": [{"key": "GEMINI_API_KEY", "prompt": "Gemini API key", "is_set": True}],
     "status": "ready", "stt_provider": "gemini"},
    {"name": "Parity Scribe (plugin)", "badge": "", "tag": "A synthetic plugin provider",
     "env_vars": [], "status": "needs_setup", "stt_provider": "parity-scribe"},
]
TRANSCRIPTION_REFUSAL = "Groq rejected the API key. Check GROQ_API_KEY."


class TranscriptionRefused(Exception):
    """A recording the synthetic backend refuses with a reason (HTTP 400 ``detail``)."""


STT_CONFIG_ROUTE = "/api/tools/toolsets/stt/config"
STT_PICK_ROUTE = "/api/tools/toolsets/stt/provider"


LIVE_WORDS = ("Synthetic", "dictated", "text")
LIVE_BYTES_PER_WORD = 16_000  # half a second of 16 kHz s16le mono per revealed word


class VoiceUxLane:
    def __init__(self):
        self.picked = None  # unset stt.provider: Local Whisper runs (signed out of Nous)
        self.live = {}  # stream -> PCM bytes heard on a transcribe-stream preview

    def audio(self, frame):
        """The bridge's AudioStreams contract for ``transcribe_preview``: partials as PCM arrives.

        Like ``/api/audio/transcribe-stream?mode=preview``: the first message is the sample rate,
        partials re-read the whole take so far, no final is ever sent, close cancels.
        """
        stream, op = frame.get("stream"), frame.get("audio")
        if not isinstance(stream, int) or isinstance(stream, bool):
            return []
        if op == "open":
            if frame.get("socket") != "transcribe_preview" or stream in self.live:
                return [{"audio_in": "closed", "stream": stream, "reason": "refused"}]
            self.live[stream] = 0
            return []
        if op == "close":
            self.live.pop(stream, None)
            return []
        if op != "pcm" or stream not in self.live:
            return []
        before = self.live[stream]
        self.live[stream] = after = before + len(base64.b64decode(frame.get("data") or ""))
        shown = min(len(LIVE_WORDS), after // LIVE_BYTES_PER_WORD)
        if shown == 0 or shown == before // LIVE_BYTES_PER_WORD:
            return []
        return [{"audio_in": "message", "stream": stream,
                 "message": {"type": "partial", "text": " ".join(LIVE_WORDS[:shown])}}]

    def http_get(self, route, params):
        if route != STT_CONFIG_ROUTE:
            return None
        # As the real router: no row is active while stt.provider is unset; stt_auto_provider names what runs.
        rows = [{**copy.deepcopy(row), "is_active": row["name"] == self.picked} for row in STT_ROWS]
        return {"name": "stt", "has_category": True, "providers": rows, "active_provider": self.picked,
                "stt_auto_provider": None if self.picked else "local",
                "selection_keys": ["stt.provider"]}

    def http_put(self, route, params):
        if route != STT_PICK_ROUTE or set(params) != {"provider"}:
            raise ValueError("unsupported_request")
        row = next((row for row in STT_ROWS if row["name"] == params["provider"]), None)
        if row is None:
            raise ValueError("http_400")
        self.picked = row["name"]
        reply = {"ok": True, "name": "stt", "provider": row["name"],
                 "written": {"stt.provider": row["stt_provider"]}}
        if row.get("managed_nous_feature"):
            reply.update(needs_nous_auth=True, feature="stt")
        return reply
