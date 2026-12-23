"""The shared Active list and row lines as the gateway serves them (`PARITY_ACTIVE_CHATS_ONLY=1`).

`session.active_chats` / `.add` / `.remove` answer with the whole list and push
`active_chats.changed` to the window, as the canonical gateway does (gateway/session_active_chats.py).
Every stored row carries `latest`, and `session.latest` is pushed when a prompt is sent.

What another client does arrives through files beside the quota log, checked independently of requests:
  active-remote-close   a session id: closed on "the phone"
  active-remote-open    a session id: opened on "the phone"
  active-archived       a session id: finished work the gateway archived, which nobody closed
  latest-push.json      {"session_id": ..., "latest": ...}: a running chat's newest action
"""
import json
import os
import re
import time
from pathlib import Path


def active_chats_enabled():
    return os.environ.get("PARITY_ACTIVE_CHATS_ONLY") == "1"


def clean(text, limit=120):
    text = re.sub(r"(?m)^[ \t]*[-*+] +\[[ xX]\][ \t]*", "", str(text or ""))
    line = " ".join(text.replace("**", "").replace("`", "").split())
    if len(line) <= limit:
        return line
    return line[:limit].rsplit(" ", 1)[0] + "…"


class ActiveChatsLane:
    def __init__(self, fixture, write):
        self.fixture = fixture
        self.write = write
        self.ids = None  # seeded on the first read, once the lane's chats exist
        self.closed = []
        self.revision = 0
        self.lines = {}

    def folder(self):
        path = self.fixture.quota_log_path
        return Path(path).parent if path else None

    def latest(self, sid):
        if sid in self.lines:
            return self.lines[sid]
        messages = [m for m in self.fixture.sessions.get(sid, {}).get("messages", [])
                    if m.get("role") in ("user", "assistant") and isinstance(m.get("content"), str)
                    and not m.get("display_kind")]
        return clean(messages[-1]["content"]).strip() or None if messages else None

    def decorate(self, rows):
        for row in rows:
            row["latest"] = self.latest(row["session_id"])
        return rows

    def seed(self):
        if self.ids is None:
            listed = [sid for sid, row in reversed(self.fixture.sessions.items())
                      if row.get("messages") and not row.get("archived")]
            self.ids = listed[2:4]
            if self.ids:
                self.lines[self.ids[0]] = "Running cargo test -p auth"

    def listing(self):
        self.seed()
        rows = {row["session_id"]: row for row in self.fixture.stored_list({})["sessions"]}
        return {"revision": self.revision, "sessions": [rows[sid] for sid in self.ids if sid in rows],
                "closed": list(self.closed)}

    def push(self):
        self.write({"jsonrpc": "2.0", "method": "event", "params": {
            "type": "active_chats.changed", "session_id": "",
            "payload": {**self.listing(), "profile_id": "synthetic-profile", "profile": "default"}}})

    def change(self, sid, add, by_person=True):
        self.seed()
        before = list(self.ids)
        if add:
            self.closed = [known for known in self.closed if known != sid]
        elif by_person and sid in self.ids:
            self.closed.insert(0, sid)
        self.ids = [known for known in self.ids if known != sid]
        if add:
            self.ids.insert(0, sid)
        if self.ids != before:
            self.revision += 1
            self.push()

    def push_latest(self, sid, line):
        self.lines[sid] = line
        self.write({"jsonrpc": "2.0", "method": "event", "params": {
            "type": "session.latest", "session_id": sid,
            "payload": {"session_id": sid, "latest": line, "latest_kind": "action", "at": time.time()}}})

    def request(self, method, p):
        if method == "session.active_chats":
            return self.listing()
        if method in ("session.active_chats.add", "session.active_chats.remove"):
            sid = p.get("session_id")
            if sid not in self.fixture.sessions:
                raise ValueError("not_found")
            add = method.endswith(".add")
            self.change(sid, add)
            key = "added" if add else "removed"
            return {key: True, **({} if add else {"deleted": False, "turn": "none"}), **self.listing()}
        if method == "prompt.submit" and p.get("session_id") in self.fixture.sessions:
            # Sending puts the chat first in Active and its words on its row, then the turn runs.
            sid, text = p["session_id"], p.get("text", "")
            self.change(sid, True)
            self.push_latest(sid, clean(text))
        return None

    def tick(self):
        folder = self.folder()
        if folder is None:
            return
        for name, add in (("active-remote-close", False), ("active-remote-open", True), ("active-archived", False)):
            marker = folder / name
            if marker.exists():
                sid = marker.read_text(encoding="utf-8").strip()
                marker.unlink()
                self.change(sid, add, by_person=name != "active-archived")
        marker = folder / "latest-push.json"
        if marker.exists():
            push = json.loads(marker.read_text(encoding="utf-8"))
            marker.unlink()
            self.push_latest(push["session_id"], push["latest"])
