"""Synthetic `/goal` session control for the native goal shelf (`PARITY_GOAL_ONLY=1`).

All content is synthetic. Sending `fixture goal` sets a goal paused waiting on
the user and publishes it over `session.control.update`. While it waits, any
other reply is held open (the turn whose reply the judge would check). A
`goal-stage` file beside the private quota log moves it on: `resume` settles the
held reply and publishes the goal active again (blocker cleared), `next-turn`
counts one more goal turn, `gave-up` publishes the hold after three missed
checks, `budget` a goal that used its whole 250-turn round, and `stale` one whose
judge gave up two days ago. `session.control.read` answers with the same
snapshot. `command.dispatch` runs `/goal continue` (a fresh round, whose kickoff
the client then submits) and `/goal clear` the way the gateway's `/goal` does.
"""
import hashlib
import json
import time

GOAL_TITLE = "Publish the synthetic release notes"
GOAL_BLOCKER = "sign in to the synthetic portal over VNC"
GOAL_BUDGET = 250
CONTINUATION = "[Continuing toward your standing goal]"
STALE_REASON = "judge model returned unparseable output 3 turns in a row"
TWO_DAYS = 2 * 86_400


class GoalLane:
    def __init__(self, fixture, stage_path):
        self.fixture = fixture
        self.stage_path = stage_path
        self.phase = ""
        self.goals = {}
        self.held = None

    def snapshot(self, status, turns, paused_reason=None, *, idle=60, verdict="blocked"):
        now = time.time()
        goal = {"title": GOAL_TITLE, "status": status, "turns_used": turns, "max_turns": GOAL_BUDGET,
                "contract": {}, "subgoals": [], "gates": [], "created_at": now - idle - 60,
                "updated_at": now - idle}
        if paused_reason:
            goal.update(paused_reason=paused_reason, last_verdict=verdict, last_reason=GOAL_BLOCKER)
        return goal

    def control(self, sid):
        goal = self.goals.get(sid)
        canonical = json.dumps({"goal": goal, "loop": None, "heartbeat": None}, sort_keys=True)
        return {"goal": goal, "loop": None, "heartbeat": None,
                "revision": hashlib.sha256(canonical.encode()).hexdigest() if goal else "", "updated_at": 0}

    def publish(self, sid, goal):
        if goal is None:
            self.goals.pop(sid, None)
        else:
            self.goals[sid] = goal
        self.fixture.event(sid, "session.control.update", {"control": self.control(sid)})

    def request(self, method, p):
        if method == "session.control.read":
            return {"control": self.control(p.get("session_id"))}
        if method == "command.dispatch" and p.get("name") == "goal":
            return self.command(p.get("session_id"), (p.get("arg") or "").strip())
        return None

    def command(self, sid, arg):
        goal = self.goals.get(sid)
        if arg == "clear":
            self.publish(sid, None)
            return {"type": "exec", "output": "⊘ Goal cleared." if goal else "No active goal."}
        if arg == "continue" and goal and goal["status"] == "paused":
            self.publish(sid, self.snapshot("active", 0))
            return {"type": "send", "message": f"{CONTINUATION} {GOAL_TITLE}", "display": "/goal continue",
                    "notice": f"▶ Goal resumed: {GOAL_TITLE}\n{GOAL_BUDGET} more turns before it pauses again."}
        return {"type": "exec", "output": "No goal to resume."}

    def submit(self, sid, text):
        """True when this lane owns the turn's reply."""
        if text.casefold() == "fixture goal":
            self.fixture.complete(sid, f"I can't publish until you {GOAL_BLOCKER}. Reply once it's done.")
            self.publish(sid, self.snapshot("paused", 3, f"waiting on you: {GOAL_BLOCKER}"))
            return True
        if text.startswith(CONTINUATION):
            self.fixture.complete(sid, "Continuing: drafting the next section of the release notes.")
            self.publish(sid, self.snapshot("active", 1))
            return True
        goal = self.goals.get(sid)
        if goal and goal["status"] == "paused" and goal.get("paused_reason", "").startswith("waiting on you: "):
            self.held = sid
            return True
        return False

    def tick(self):
        if not self.stage_path or not self.stage_path.exists():
            return
        phase = self.stage_path.read_text().strip()
        if phase == self.phase:
            return
        self.phase = phase
        if phase == "resume" and self.held:
            sid, self.held = self.held, None
            self.fixture.complete(sid, "Signed in. Picking the release notes back up.")
            self.publish(sid, self.snapshot("active", 3))
        elif phase == "next-turn":
            for sid, goal in list(self.goals.items()):
                if goal["status"] == "active":
                    self.publish(sid, self.snapshot("active", goal["turns_used"] + 1))
        elif phase == "gave-up":
            for sid, goal in list(self.goals.items()):
                self.publish(sid, self.snapshot("paused", goal["turns_used"],
                                                f"still blocked after 3 checks: {GOAL_BLOCKER}"))
        elif phase == "budget":
            for sid in list(self.goals):
                self.publish(sid, self.snapshot("paused", GOAL_BUDGET,
                                                f"turn budget exhausted ({GOAL_BUDGET}/{GOAL_BUDGET})",
                                                verdict="continue"))
        elif phase == "stale":
            for sid, goal in list(self.goals.items()):
                self.publish(sid, self.snapshot("paused", goal["turns_used"], STALE_REASON,
                                                idle=TWO_DAYS + 60, verdict="continue"))
