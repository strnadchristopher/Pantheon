"""Attached audio and video and what the chat's model takes natively (`PARITY_MEDIA_ONLY=1`).

``media.input_modes`` answers as gateway/session_media_modes.py does for a model that listens to
audio but reads video as text; ``media.attach_bytes`` stages a recording; each sent prompt's
attachments are written to ``sent-media.json`` beside the quota log for the journey to check.
"""
import json
import os


def media_enabled():
    return os.environ.get("PARITY_MEDIA_ONLY") == "1"


class MediaLane:
    MIMES = {"wav": "audio/wav", "mp4": "video/mp4"}

    def __init__(self, fixture):
        self.fixture = fixture

    def request(self, method, p):
        if method not in ("media.input_modes", "media.attach_bytes") or not media_enabled():
            return None
        if not self.fixture.sessions.get(p.get("session_id")):
            return None
        if method == "media.input_modes":
            return {"audio": "native", "video": "text", "video_read": False, "model": "Fixture model"}
        ext = p["ext"]
        mime = self.MIMES[ext]
        assert len(p["content_base64"]) > 10 and p["filename"].endswith("." + ext)
        return {"path": "/synthetic/attachments/" + p["filename"], "mime": mime}

    def record_sent(self, p):
        if media_enabled():
            self.fixture.quota_log_path.with_name("sent-media.json").write_text(json.dumps(p.get("attachments", [])))
