"""A turn that fails on a used-up subscription and is retried on another (`PARITY_TURN_RETRY_ONLY=1`).

A prompt starting "Check the fixture" fails as gateway/turn_failure_kind.py describes it: a
``failed_turn`` row carrying the error surface and its alternatives. ``prompt.retry_with`` on the
offered route drops that row and completes the turn, as gateway/session_retry_with.py does.

A prompt starting "Pick up the old chat" is held the way agent/cold_compaction.py holds a cold long
chat it could not compact (``compaction_held``). ``prompt.retry_with`` with ``cold_compaction``
"compact" marks the user row ``compacted_before`` and completes; "send" completes as it is.

A prompt starting "Start the long refactor" keeps running. A steer starting "oh and" is then
read the way the agent reads one (its own ``display_kind: steer`` user row) and acknowledged
with a live 👍 ``message.reaction`` on that row, no text reply; the turn ends a moment later.
"""
import os
import time


def turn_retry_enabled():
    return os.environ.get("PARITY_TURN_RETRY_ONLY") == "1"


class TurnRetryLane:
    SURFACE = {"kind": "subscription_exhausted",
               "sentence": "Claude Work has used its limit for this window.",
               "alternatives": [{"route": "claude-backup", "label": "Claude Backup", "model": "mock-model"}]}

    HELD = {"kind": "compaction_held", "tokens": 412_300,
            "sentence": "This chat is long and its cache has gone cold, and compacting it didn't work "
                        "(about 412k tokens). Your message is waiting: send it as it is, or try compacting again."}

    def __init__(self, fixture):
        self.fixture = fixture
        # (session, steer text, when it arrived) until it is read; then (session, when it was reacted to).
        self.steer = None
        self.reacted = None

    def steered(self, sid, text):
        """A steer arrived for the running turn; the fixture gives it its ordinary receipt."""
        if turn_retry_enabled() and text.startswith("oh and"):
            self.steer = (sid, text, time.monotonic())

    def tick(self):
        if self.steer and time.monotonic() - self.steer[2] > 0.4:
            sid, text, _ = self.steer
            self.steer = None
            row_id = self.fixture.append_message(sid, "user", text)
            reactions = [{"emoji": "\U0001F44D", "author": "agent", "at": time.time()}]
            self.fixture.sessions[sid]["messages"][-1].update(
                display_kind="steer", display_metadata={"reactions": reactions})
            self.fixture.event(sid, "message.reaction", {"row_id": row_id, "reactions": reactions, "role": "user"})
            self.reacted = (sid, time.monotonic())
        if self.reacted and time.monotonic() - self.reacted[1] > 1.5:
            sid, _ = self.reacted
            self.reacted = None
            self.fixture.complete(sid, "Refactored the parser and renamed the module.")

    def request(self, method, p):
        if method == "session.steer":  # seen before composer_request answers it; never claimed here
            self.steered(p["session_id"], p["text"])
        if method != "prompt.retry_with" or not turn_retry_enabled():
            return None
        row = self.fixture.sessions[p["session_id"]]
        cold = p.get("cold_compaction")
        assert p["request_id"] and (p["route"] == "claude-backup" if cold is None else cold in ("send", "compact"))
        if row["messages"][-1].get("display_kind") == "failed_turn":
            row["messages"].pop()
        if cold == "compact":
            row["messages"][-1]["display_metadata"] = {"compacted_before": {"from": 412_300, "to": 38_400}}
        self.fixture.complete(p["session_id"], "The retry completed." if cold is None else "Picked it back up.")
        return {"admission_id": p["request_id"], "status": "terminal", "session_id": p["session_id"]}

    def submit(self, sid, text):
        """Fail the turn (True) when it is this journey's prompt."""
        studio_seat_move(self.fixture, sid, self.fixture.sessions[sid])
        if not turn_retry_enabled() or not text.startswith(("Check the fixture", "Pick up the old chat",
                                                             "Start the long refactor")):
            return False
        if text.startswith("Start the long refactor"):
            return True  # runs until its steer is read
        surface = dict(self.HELD if text.startswith("Pick up") else self.SURFACE)
        row = self.fixture.sessions[sid]
        self.fixture.append_message(sid, "assistant", surface["sentence"])
        row["messages"][-1].update(display_kind="failed_turn", display_metadata={"error_surface": surface})
        row["running"] = False
        self.fixture.event(sid, "message.complete", {"status": "error", "text": None, "error_surface": surface})
        return True


def studio_seat_move(fixture, sid, row):
    """PARITY_STUDIO_ONLY: the gateway found the chat's seat cannot run its model (a learned refusal),
    so it moves the chat to Claude Max before the send and says so once (gateway/session_assist.py
    route_notice). The journey arms it with a ``studio-seat-move`` file beside its log."""
    move = fixture.studio and fixture.quota_log_path and fixture.quota_log_path.with_name("studio-seat-move")
    if move and move.exists():
        move.unlink()
        row["provider"] = "claude-max"
        fixture.event(sid, "session.updated", {"provider": "claude-max", "model": row["model"],
                                               "route_notice": "Switched to Claude Max for Claude Opus 5.5"})
