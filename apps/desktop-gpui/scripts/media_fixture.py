"""Attached audio and video and what the chat's model takes natively (`PARITY_MEDIA_ONLY=1`).

``media.input_modes`` answers as gateway/session_media_modes.py does for a model that listens to
audio but reads video as text; ``media.attach_bytes`` stages a recording; each sent prompt's
attachments are written to ``sent-media.json`` beside the quota log for the journey to check.
"""
import json
import os
import struct
import zlib

# Four flat quadrants (top-left, top-right, bottom-left, bottom-right), so painted
# pixels can be read back.
QUADRANTS = ((220, 40, 40), (40, 180, 60), (40, 70, 220), (235, 200, 30))


def quadrant_png(width, height):
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            rows.extend(QUADRANTS[(y >= height // 2) * 2 + (x >= width // 2)])

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b""))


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
