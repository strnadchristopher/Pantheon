"""A turn that fails on a used-up subscription and is retried on another (`PARITY_TURN_RETRY_ONLY=1`).

A prompt starting "Check the fixture" fails as gateway/turn_failure_kind.py describes it: a
``failed_turn`` row carrying the error surface and its alternatives. ``prompt.retry_with`` on the
offered route drops that row and completes the turn, as gateway/session_retry_with.py does.
"""
import os


def turn_retry_enabled():
    return os.environ.get("PARITY_TURN_RETRY_ONLY") == "1"


class TurnRetryLane:
    SURFACE = {"kind": "subscription_exhausted",
               "sentence": "Claude Work has used its limit for this window.",
               "alternatives": [{"route": "claude-backup", "label": "Claude Backup", "model": "mock-model"}]}

    def __init__(self, fixture):
        self.fixture = fixture

    def request(self, method, p):
        if method != "prompt.retry_with" or not turn_retry_enabled():
            return None
        row = self.fixture.sessions[p["session_id"]]
        assert p["route"] == "claude-backup" and p["request_id"]
        if row["messages"][-1].get("display_kind") == "failed_turn":
            row["messages"].pop()
        self.fixture.complete(p["session_id"], "The retry completed.")
        return {"admission_id": p["request_id"], "status": "terminal", "session_id": p["session_id"]}

    def submit(self, sid, text):
        """Fail the turn (True) when it is this journey's prompt."""
        if not (turn_retry_enabled() and text.startswith("Check the fixture")):
            return False
        surface = dict(self.SURFACE)
        row = self.fixture.sessions[sid]
        self.fixture.append_message(sid, "assistant", surface["sentence"])
        row["messages"][-1].update(display_kind="failed_turn", display_metadata={"error_surface": surface})
        row["running"] = False
        self.fixture.event(sid, "message.complete", {"status": "error", "text": None, "error_surface": surface})
        return True
