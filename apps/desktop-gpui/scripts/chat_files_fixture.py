"""Chat files lane fixture: one stored chat that delivers every kind of file.

The files live under the acceptance home (so "Open with default app" and "Show in folder"
find them on this computer); the gateway file routes (`/api/fs/read-text`,
`/api/fs/read-data-url`) answer from the same files, as the real gateway does, and say
404 or 413 the way it does. Every read is logged for the journey.
"""
import base64
import json
import os
import time
from pathlib import Path

CHAT_FILES_SESSION = "chat-files"
CHAT_FILES_OTHER = "chat-files-other"
CHAT_FILES_LARGE_BYTES = 2 * 1024 * 1024
CHAT_FILES_PREVIEW_BYTES = 512 * 1024
CHAT_FILES_LANGUAGES = {".py": "python", ".md": "markdown", ".log": "text", ".json": "json", ".csv": "csv"}
CHAT_FILES_MIME = {".png": "image/png", ".md": "text/markdown", ".py": "text/x-python", ".zip": "application/zip",
        ".log": "text/plain", ".dat": "application/octet-stream", ".pdf": "application/pdf"}

CHAT_FILES_NOTES = """# Release notes

The desktop now opens files where you can read them.

## What changed
- A plain click on a delivered file opens it over the chat.
- **Save as…**, *Show in folder* and Copy path are one step away.

```python
def opened(path):
    return path.endswith(".md")
```

> Reading starts at once: no second click.
"""

CHAT_FILES_CODE = '''"""Parse the release report into rows."""
import csv


def rows(path):
    with open(path, newline="") as handle:
        return [row for row in csv.DictReader(handle) if row.get("status") != "skip"]
'''



class ChatFilesLane:
    """Its seed and its two file routes (names kept apart: the fixture is one concatenated script)."""

    @staticmethod
    def root():
        return Path(os.environ["HOME"]) / "chat-files"

    @staticmethod
    def paths():
        base = ChatFilesLane.root()
        return {
            "notes": base / "notes.md",
            "code": base / "report_parser.py",
            "image": base / "chart.png",
            "large": base / "server.log",
            "missing": base / "deleted-results.csv",
            "binary": base / "firmware.dat",
            "archive": base / "release-bundle.zip",
            "huge": base / "telemetry-dump.json",
            "unicode": base / "Q4 plan – ünïcode notes.md",
        }

    @staticmethod
    def write_files(quadrant_png):
        files = ChatFilesLane.paths()
        ChatFilesLane.root().mkdir(parents=True, exist_ok=True)
        files["notes"].write_text(CHAT_FILES_NOTES, encoding="utf-8")
        wide = "# " + "a line wider than the view " * 16 if os.environ.get("PARITY_SCROLLBAR_ONLY") == "1" else ""
        files["code"].write_text(CHAT_FILES_CODE + wide, encoding="utf-8")
        files["image"].write_bytes(quadrant_png(320, 200))
        line = "2026-12-21T09:00:00Z INFO gateway request served in 12 ms\n"
        files["large"].write_text(line * (CHAT_FILES_LARGE_BYTES // len(line) + 1), encoding="utf-8")
        files["binary"].write_bytes(bytes(range(256)) * 64)
        files["archive"].write_bytes(b"PK\x05\x06" + bytes(18))
        files["huge"].write_text('{"note": "the gateway refuses this one as too large"}\n', encoding="utf-8")
        files["unicode"].write_text("# Q4 plan\n\nA path with spaces and ünïcode still opens.\n", encoding="utf-8")
        files["missing"].unlink(missing_ok=True)
        return files

    @staticmethod
    def seed(fixture, quadrant_png):
        files = ChatFilesLane.write_files(quadrant_png)
        media = "\n\n".join(f"MEDIA:{files[k]}" for k in
                            ("notes", "code", "image", "large", "missing", "binary", "archive", "huge"))
        reply = ("Here is everything from the release run.\n\n" + media
                 + f"\n\nThe plan is in [the Q4 plan](<{files['unicode']}>).\n\n"
                 + "```python\nprint('release ready')\n```")
        fixture.sessions[CHAT_FILES_SESSION] = {"title": "Release files", "running": False, "seq": 0, "generation": 0,
                                     "prompts": [], "messages": [
                                         {"role": "user", "text": "Collect the release files.", "row_id": 950001},
                                         {"role": "assistant", "text": reply, "row_id": 950002}]}
        fixture.sessions[CHAT_FILES_OTHER] = {"title": "Another chat", "running": False, "seq": 0, "generation": 0,
                                   "prompts": [], "messages": [
                                       {"role": "user", "text": "Anything new?", "row_id": 950101},
                                       {"role": "assistant", "text": "Nothing new here.", "row_id": 950102}]}
        return True

    @staticmethod
    def log(params, route):
        reads = ChatFilesLane.root().parent / "chat-files-reads.jsonl"
        with reads.open("a", encoding="utf-8") as handle:
            handle.write(json.dumps({"route": route, "path": params.get("path"),
                                     "session_id": params.get("session_id")}) + "\n")

    @staticmethod
    def http_get(route, params):
        """The two file routes for files under the fixture root; None for anything else."""
        if route not in ("/api/fs/read-text", "/api/fs/read-data-url"):
            return None
        path = Path(params.get("path") or "")
        if ChatFilesLane.root() not in path.parents:
            return None
        ChatFilesLane.log(params, route)
        if not path.is_file():
            raise ValueError("http_404")
        if path.name == "telemetry-dump.json":
            raise ValueError("http_413")
        data = path.read_bytes()
        if route == "/api/fs/read-data-url":
            mime = CHAT_FILES_MIME.get(path.suffix, "application/octet-stream")
            return {"dataUrl": f"data:{mime};base64," + base64.b64encode(data).decode()}
        if path.name == "server.log":
            time.sleep(1.2)  # a large file reads for a moment: the viewer shows it loading
        binary = b"\x00" in data[:4096]
        return {"text": data[:CHAT_FILES_PREVIEW_BYTES].decode("utf-8", errors="replace"), "binary": binary,
                "language": CHAT_FILES_LANGUAGES.get(path.suffix, "text"), "byteSize": len(data),
                "truncated": len(data) > CHAT_FILES_PREVIEW_BYTES, "path": str(path)}
