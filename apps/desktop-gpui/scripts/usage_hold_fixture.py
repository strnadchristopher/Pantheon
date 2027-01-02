"""A chat held because its subscription ran out (`PARITY_USAGE_HOLD_ONLY=1`), as docs/usage-hold-contract.md
describes it. The fixture is the gateway: it alone switches, waits and continues.

A prompt starting "run out" fails a moment later and opens a hold. Choosing "Claude 1" continues the
work here; choosing OpenAI fails to compact and continues in a new chat. ``session.info`` names the login:
the one chosen, or what a ``usage-hold-login`` file beside the call log says. A ``usage-hold-other`` file
beside the call log is another client pressing Claude 1. This client's presses go to ``usage-hold-calls``.

``/release-notes`` is a skill. A ``usage-hold-cut`` file ("drop" or "stall") catches the next time it is
expanded: the login turns paid, ``usage-hold-was-cut`` appears, and the gateway dies or stops answering.
"""
import os
import signal
import time

# The app joins the fixture modules into one script; only standalone tests import them.
if "start_activity_worker" not in globals():
    from activity_fixture import start_activity_worker


def usage_hold_enabled():
    return os.environ.get("PARITY_USAGE_HOLD_ONLY") == "1"


class UsageHoldLane:
    STEP = 1.2

    def __init__(self, fixture):
        self.logins = {}
        self.fixture, self.holds, self.failing, self.steps = fixture, {}, None, []
        self.revision = int(time.time() * 1000)  # a gateway that starts again goes on above the last one

    def beside(self, name):
        return self.fixture.quota_log_path.with_name(name)

    def options(self, resets_at):
        model = {"model": "mock-model", "model_label": "Opus 5.6"}
        return [{"id": "switch:claude-1", "kind": "switch", "label": "Claude 1", "route": "claude-1",
                 "remaining_pct": 64.0, **model},
                {"id": "switch:claude-2", "kind": "switch", "label": "Claude 2", "route": "claude-2",
                 "remaining_pct": None, **model},
                {"id": "switch:fork-openai", "kind": "switch", "label": "OpenAI", "route": "fork-openai",
                 "model": "sample-openai", "model_label": "6.3 Astra", "remaining_pct": 82.0},
                {"id": "wait", "kind": "wait", "label": "Wait for reset", "resets_at": resets_at}]

    def change(self, sid, **fields):
        self.revision += 1
        self.holds[sid].update(fields, revision=self.revision)
        self.fixture.event(sid, "usage_hold.changed", {"hold": dict(self.holds[sid])})

    def open(self, sid):
        hold_id, resets_at = f"uh_{self.revision}", time.time() + 3 * 3600
        surface = {"kind": "rate_limited", "sentence": "Claude Max ran out of usage.", "usage_hold_id": hold_id,
                   "alternatives": [{"route": "claude-1", "label": "Claude 1", "model": "mock-model"}]}
        row = self.fixture.sessions[sid]
        self.fixture.append_message(sid, "assistant", surface["sentence"])
        row["messages"][-1].update(display_kind="failed_turn", display_metadata={"error_surface": surface})
        row["running"] = False
        self.fixture.event(sid, "message.complete", {"status": "error", "text": None, "error_surface": surface})
        self.holds[sid] = {
            "hold_id": hold_id, "session_id": sid, "reason": "usage_limit", "sentence": surface["sentence"],
            "exhausted": {"route": "claude-max", "label": "Claude Max", "model": "mock-model",
                          "model_label": "Opus 5.6"},
            "resets_at": resets_at, "opened_at": time.time(), "selection": None, "phase": None, "error": None,
            "resolution": None}
        self.change(sid, state="offered", options=self.options(resets_at))

    def switch(self, sid, option):
        self.change(sid, state="switching", options=[], phase="compacting", selection={
            **{key: option[key] for key in ("kind", "route", "label", "model", "model_label")},
            "option_id": option["id"], "chosen_at": time.time()})
        self.steps.append((time.monotonic() + self.STEP, sid, option))

    def finish(self, sid, option):
        moved = "usage-hold-moved" if option["route"] == "fork-openai" else None
        if moved:
            self.fixture.sessions[moved] = {
                "title": "Continue the work", "running": False, "seq": 0, "generation": 0, "prompts": [], "messages": []}
            self.fixture.append_message(moved, "assistant", "Continuing from the earlier chat.")
        self.logins[moved or sid] = option["route"]
        self.change(sid, state="resolved", phase=None, resolution={
            "outcome": "continued_in_new_chat" if moved else "continued", "resolved_by": "choice",
            "resolved_at": time.time(), "route": option["route"], "model": option["model"],
            "model_label": option["model_label"], "continued_session_id": moved})
        if not moved:
            self.fixture.complete(sid, "Picked the work back up.")

    def tick(self):
        if not usage_hold_enabled():
            return
        now = time.monotonic()
        if self.failing and now > self.failing[1]:
            sid, self.failing = self.failing[0], None
            self.open(sid)
        due = [step for step in self.steps if now > step[0]]
        self.steps = [step for step in self.steps if now <= step[0]]
        for _, sid, option in due:
            self.finish(sid, option)
        if self.beside("usage-hold-other").exists():
            self.beside("usage-hold-other").unlink()
            sid = next(sid for sid, hold in self.holds.items() if hold["state"] == "offered")
            self.switch(sid, self.holds[sid]["options"][0])

    def current(self, sid):
        hold = self.holds.get(sid)
        return dict(hold) if hold and hold["state"] != "resolved" else None

    def request(self, method, p):
        if usage_hold_enabled() and method == "session.info" and p["session_id"] in self.fixture.sessions:
            said = self.beside("usage-hold-login")
            login = said.read_text() if said.exists() else self.logins.get(p["session_id"], "claude-max")
            return {**self.fixture.snapshot_info(p["session_id"]), "provider": login}
        if usage_hold_enabled() and method == "complete.slash":
            return {"items": [{"text": "/release-notes", "meta": "⚡ Draft release notes", "kind": "skill"}]}
        if usage_hold_enabled() and method == "command.dispatch" and p["name"] == "release-notes":
            return self.expand()
        if not usage_hold_enabled() or not method.startswith("usage_hold."):
            return None
        sid = p["session_id"]
        hold = self.holds.get(sid)
        if method == "usage_hold.get":
            return {"hold": hold}
        with self.beside("usage-hold-calls").open("a", encoding="utf-8") as calls:
            calls.write(p["option_id"] + "\n")
        assert hold and p["request_id"] and p["hold_id"] == hold["hold_id"]
        if hold["state"] != p["expected_state"]:
            return {"outcome": "already_resolved" if hold["state"] == "resolved" else "already_chosen", "hold": hold}
        if p["option_id"] == "dismiss":
            self.change(sid, state="resolved", options=[], resolution={
                "outcome": "dismissed", "resolved_by": "dismiss", "resolved_at": time.time()})
        else:
            option = next(o for o in hold["options"] if o["id"] == p["option_id"])
            if option["kind"] == "wait":
                self.change(sid, state="waiting", options=hold["options"][:-1])
            else:
                self.switch(sid, option)
        return {"outcome": "accepted", "hold": dict(self.holds[sid])}

    def expand(self):
        cut = self.beside("usage-hold-cut")
        if cut.exists():
            how = cut.read_text()
            cut.unlink()
            self.beside("usage-hold-login").write_text("fork-deepseek")
            self.beside("usage-hold-was-cut").touch()
            if how == "drop":
                os.kill(os.getpid(), signal.SIGTERM)
            time.sleep(60)
        return {"type": "skill", "message": "Draft synthetic release notes."}

    def submit(self, sid, text):
        if not usage_hold_enabled() or not text.startswith("run out"):
            return False
        if "subagent" in text:
            self.fixture.activity = {"session": sid, "children": {}, "processes": []}
            start_activity_worker(self.fixture, sid, "helper", "Check the open review", "Open review", 40)
        self.failing = (sid, time.monotonic() + 2.5)
        return True
