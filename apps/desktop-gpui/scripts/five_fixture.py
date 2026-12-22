"""Synthetic producers for context use, recovery and upstream review (`PARITY_FIVE_ONLY=1`). All content is synthetic.

- `fixture usage`: a turn whose completion carries context usage.
- `session.context_breakdown`: a measured reading; the `context-unknown` flag file beside the
  private quota log reports a model with no known window.
- `fixture interrupt`: a turn the gateway ends `interrupted` without anyone pressing Stop.
- `fixture stall`: a held turn that `session.activity` reports as stalled until it is stopped.
- `five-unanswered`: a stored chat whose last message never got a reply.
- `upstream.*`: a briefing with a conflicting group (recorded paths, checked against an older
  commit), a clean group checked against the current checkout, and a take that records its tests.
"""
import copy
import os
import time

FIVE_UPDATES = "five-updates"
FIVE_UNANSWERED = "five-unanswered"
FIVE_HEAD = "4f1c2e9a7b3d5c60"
FIVE_OLD_BASE = "9a8b7c6d5e4f3a21"
FIVE_GROUPS = [
    {"id": "a1b2c3d4e5f6", "title": "fix(providers): retry a dropped stream (#2211)", "category": "recommended",
     "why": "Maintenance or compatibility fix on files shared with upstream.", "files": ["agent/stream_retry.py"],
     "conflict": False, "state": "recommended", "reason": "", "pantheon_commit": None,
     "base": FIVE_HEAD, "conflict_files": [], "review_branch": None, "checks": None},
    {"id": "0f9e8d7c6b5a", "title": "feat(tui): compact tool rows (#2198)", "category": "conflicts",
     "why": "Cherry-pick conflicts with the current Pantheon tree.",
     "files": ["ui-tui/src/tools.tsx", "tui_gateway/render.py"], "conflict": True, "state": "conflicts",
     "reason": "", "pantheon_commit": None, "base": FIVE_OLD_BASE,
     "conflict_files": ["tui_gateway/render.py"], "review_branch": None, "checks": None},
]


class FiveLane:
    def __init__(self, fixture, log_path):
        self.fixture = fixture
        self.on = os.environ.get("PARITY_FIVE_ONLY") == "1"
        self.flags = log_path.parent if log_path else None
        self.stalled: set[str] = set()
        self.groups = copy.deepcopy(FIVE_GROUPS)
        # Context tokens per session after each synthetic turn: one figure for both producers.
        self.used: dict[str, int] = {}

    def flag(self, name):
        path = self.flags / name if self.flags else None
        if path is not None and path.exists():
            path.unlink()
            return True
        return False

    def seed(self):
        if not self.on:
            return
        base = {"running": False, "seq": 0, "generation": 0, "prompts": []}
        self.fixture.sessions[FIVE_UNANSWERED] = {**base, "title": "Unanswered release question", "messages": [
            {"role": "user", "text": "Draft the synthetic release notes", "row_id": 880001},
            {"role": "assistant", "text": "Here is a first draft of the synthetic notes.", "row_id": 880002},
            {"role": "user", "text": "Now shorten them to three bullets", "row_id": 880003}]}
        self.fixture.sessions[FIVE_UPDATES] = {**base, "title": "Updates", "source": "updates", "messages": []}

    # ── requests ──────────────────────────────────────────────────────────────────────────────

    def request(self, method, p):
        if not self.on:
            return None
        sid = p.get("session_id")
        if method == "session.activity" and sid in self.stalled:
            return {"state": "stalled", "name": "Fixture", "reason": "No output for 7 minutes",
                    "last_activity_at": time.time() - 430, "seconds_since_activity": 430,
                    "last_model_call": None, "last_tool_call": None, "background": [], "events": []}
        if method == "session.interrupt" and sid in self.stalled:
            self.stalled.discard(sid)
            return None  # the base fixture ends the turn `interrupted`
        if method == "session.context_breakdown" and sid in self.fixture.sessions:
            return self.context(sid)
        if method == "upstream.status":
            return self.briefing()
        if method == "upstream.open":
            return {"session_id": FIVE_UPDATES}
        if method == "upstream.decide":
            return self.decide(p)
        return None

    def capabilities(self):
        return ["upstream-intake-v1"] if self.on else []

    # ── context use ───────────────────────────────────────────────────────────────────────────

    def context(self, sid):
        if self.flag("context-unknown"):
            return {"context_max": 0, "context_used": 0}
        return {"context_max": 200000, "context_used": self.used.get(sid, 13400)}

    # ── turns ─────────────────────────────────────────────────────────────────────────────────

    def submit(self, sid, text):
        if not self.on:
            return False
        fixture = self.fixture
        lowered = text.casefold()
        if lowered == "fixture usage":
            self.complete(sid, "Fixed the ordering bug in the synthetic release notes and updated the docs.",
                          used=self.used.get(sid, 140000) + 10000)
            return True
        if lowered == "fixture interrupt":
            # The owner restarted under this turn: it ends without anyone pressing Stop.
            fixture.complete(sid, "", "interrupted")
            return True
        if lowered == "fixture stall":
            self.stalled.add(sid)
            return True
        if text == "Continue where you left off.":
            self.complete(sid, "Picking up where the interrupted turn stopped: the notes are now three bullets.",
                          used=24000)
            return True
        return False

    def complete(self, sid, text, used):
        fixture = self.fixture
        self.used[sid] = used
        final_row_id = fixture.append_message(sid, "assistant", text)
        for offset, part in ((0, text[:9]), (9, text[9:])):
            fixture.event(sid, "message.delta", {"text": part, "offset": offset})
        fixture.sessions[sid]["running"] = False
        fixture.event(sid, "message.complete", {
            "text": text, "status": "complete",
            "usage": {"context_used": used, "context_max": 200000, "context_percent": round(used / 2000),
                      "context_source": "provider_usage", "context_estimated": False},
            "persisted_turn": {"row_ids": [final_row_id], "complete": False, "final_assistant_row_id": final_row_id}})

    # ── upstream ──────────────────────────────────────────────────────────────────────────────

    def briefing(self):
        pending = {"recommended", "consider", "conflicts"}
        return {"session_id": FIVE_UPDATES, "count": sum(g["state"] in pending for g in self.groups),
                "scanned_at": "2026-12-14T08:15:42.120000+00:00", "head": FIVE_HEAD,
                "groups": copy.deepcopy(self.groups)}

    def decide(self, p):
        group = next((g for g in self.groups if g["id"] == p.get("group")), None)
        if group is None or group["state"] != group["category"]:
            raise ValueError("upstream_action_failed")
        if p.get("action") == "take":
            branch = f"upstream/2026-12-14-retry-a-dropped-stream-{group['id']}"
            group.update(state="taken", pantheon_commit="c0ffee1234567890", review_branch=branch,
                         reason=f"{branch}. 1 focused test command(s) passed.",
                         checks=["bash scripts/run_tests.sh tests/agent/test_stream_retry.py"])
        else:
            group.update(state="skipped", reason=p.get("reason") or "Skipped")
        return self.briefing()
