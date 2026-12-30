"""Needs You and Done as the gateway serves them (`PARITY_NOTIFICATIONS_ONLY=1`), per
docs/notifications-contract.md. The journey writes ``notice-steps.json`` beside the quota log; each step is
sent once. Every ``notifications.*`` call is logged to ``notice-calls.json``.
"""
import json
import os

NOTICE_CHAT = "notice-chat"
NOTICE_MESSAGES = {"already_answered": "Already answered on another device. Nothing was done.",
                   "expired": "That question is no longer waiting. Nothing was done."}


def notifications_enabled():
    return os.environ.get("PARITY_NOTIFICATIONS_ONLY") == "1"


class NotificationsLane:
    def __init__(self, fixture, write):
        self.fixture, self.write = fixture, write
        self.on = notifications_enabled()
        self.held, self.ended, self.taps, self.calls = {}, {}, {}, []
        self.busy = 0
        if self.on:
            fixture.sessions[NOTICE_CHAT] = {
                "title": "Usage hold", "running": False, "seq": 0, "generation": 0, "prompts": [],
                "model": "mock-model", "messages": [{"role": "user", "content": "Check the usage hold"},
                                                    {"role": "assistant", "content": "The usage hold is ready."}]}

    def features(self):
        return ["notifications"] if self.on else []

    def beside(self, name):
        return self.fixture.quota_log_path.with_name(name)

    def send(self, kind, payload):
        self.write({"jsonrpc": "2.0", "method": "event", "params": {"type": kind, "session_id": "", "payload": payload}})

    def clear(self, nid, reason):
        note = self.held[nid]
        if note["state"] == "open":
            note.update(state="cleared", cleared_reason=reason)
            self.send("notification.changed", {"notification": note})
            return 1
        return 0

    def tick(self):
        if not self.on or not (steps := self.beside("notice-steps.json")).exists():
            return
        todo = json.loads(steps.read_text(encoding="utf-8"))
        steps.unlink()
        for step in todo:
            if note := step.get("open"):
                self.held[note["id"]] = note
                self.send("notification.changed", {"notification": note})
            elif nid := step.get("replay"):
                self.send("notification.changed", {"notification": self.held[nid]})
            elif nid := step.get("clear"):
                self.clear(nid, "answered")
            elif nid := step.get("ended"):  # moved on, and this device has not heard yet
                self.ended[nid] = step["outcome"]
            elif step.get("busy"):
                self.busy = step["busy"]
            else:
                self.send(step["event"], step.get("payload", {}))

    def request(self, method, p):
        if not self.on or not method.startswith("notifications."):
            return None
        self.calls.append({"method": method, **p})
        self.beside("notice-calls.json").write_text(json.dumps(self.calls), encoding="utf-8")
        if method == "notifications.list":
            return {"notifications": [note for note in reversed(self.held.values()) if note["state"] == "open"]}
        if method == "notifications.clear":
            return {"cleared": sum(self.clear(nid, p["reason"]) for nid in p["ids"] if nid in self.held)}
        if self.busy:
            self.busy -= 1
            raise ValueError("queue_full")
        nid, note = p["id"], self.held.get(p["id"])
        outcome = self.ended.get(nid) or ("accepted" if self.taps.setdefault(nid, p["request_id"]) == p["request_id"]
                                          else "already_answered")
        if note:
            self.clear(nid, "answered")
        return {"outcome": outcome, "message": NOTICE_MESSAGES.get(outcome, "Answered."), "notification": note}
