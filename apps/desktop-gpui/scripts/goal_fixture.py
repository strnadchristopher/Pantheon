"""Synthetic `/goal` session control for the native goal shelf (`PARITY_GOAL_ONLY=1`).

All content is synthetic. Sending `fixture goal` sets a goal paused waiting on
the user and publishes it over `session.control.update`. While it waits, any
other reply is held open (the turn whose reply the judge would check). A
`goal-stage` file beside the private quota log moves it on: `resume` settles the
held reply and publishes the goal active again (blocker cleared), `next-turn`
counts one more goal turn, and `gave-up` publishes the hold after three missed
checks. `session.control.read` answers with the same snapshot.
"""
import hashlib
import json

GOAL_TITLE = "Publish the synthetic release notes"
GOAL_BLOCKER = "sign in to the synthetic portal over VNC"


class GoalLane:
    def __init__(self, fixture, stage_path):
        self.fixture = fixture
        self.stage_path = stage_path
        self.phase = ""
        self.goals = {}
        self.held = None

    def snapshot(self, status, turns, paused_reason=None):
        goal = {"title": GOAL_TITLE, "status": status, "turns_used": turns, "max_turns": 20,
                "contract": {}, "subgoals": [], "gates": [], "created_at": 1700000000.0}
        if paused_reason:
            goal.update(paused_reason=paused_reason, last_verdict="blocked", last_reason=GOAL_BLOCKER)
        return goal

    def control(self, sid):
        goal = self.goals.get(sid)
        canonical = json.dumps({"goal": goal, "loop": None, "heartbeat": None}, sort_keys=True)
        return {"goal": goal, "loop": None, "heartbeat": None,
                "revision": hashlib.sha256(canonical.encode()).hexdigest() if goal else "", "updated_at": 0}

    def publish(self, sid, goal):
        self.goals[sid] = goal
        self.fixture.event(sid, "session.control.update", {"control": self.control(sid)})

    def request(self, method, p):
        if method != "session.control.read":
            return None
        return {"control": self.control(p.get("session_id"))}

    def submit(self, sid, text):
        """True when this lane owns the turn's reply."""
        if text.casefold() == "fixture goal":
            self.fixture.complete(sid, f"I can't publish until you {GOAL_BLOCKER}. Reply once it's done.")
            self.publish(sid, self.snapshot("paused", 3, f"waiting on you: {GOAL_BLOCKER}"))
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
