"""Synthetic approvals (`PARITY_APPROVALS_ONLY=1`), speaking the contract of gateway/session_pending_controls.py
and gateway/session_waiting.py. All content is synthetic.

In a chat, a message picks what the agent asks: "Tidy the agent notes" writes a protected file (60 s to
answer), "Clear the old caches" runs a command with all four choices, "Rename the module" lets its approval
run out after a few seconds, "Name the release" asks a question with choices, "Draft the invitation" asks
one to be typed. `approval.missed` asks again or dismisses, as the gateway does.

`approvals.settings` holds what Settings shows; the `approvals-settings` file beside the quota log makes the
next calls fail (`refuse`), or answer as a gateway without the method (`older`).

In Oracle's attention feed (the attention lane is on, with these rows instead of its own) and on Gimme's
board: an approval, a question, an approval that timed out, a stopped task and finished work.
"""
import os
import time


def approvals_enabled():
    return os.environ.get("PARITY_APPROVALS_ONLY") == "1"


AP_NOTES = {"command": "<write to AGENTS.md>", "choices": ["once", "deny"], "timeout_s": 60,
            "targets": ["/synthetic/gimme/AGENTS.md"], "why": "Protected agent-instruction file",
            "description": "Write to protected agent-instruction file(s): AGENTS.md. These files steer future agent "
                           "behavior; approval is always required (not bypassed by auto-approve)."}
AP_CACHES = {"command": "find ~/synthetic/gimme/build -name '*.cache' -mtime +30 -print0 | xargs -0 rm -rf",
             "choices": ["once", "session", "always", "deny"], "description": "recursive delete", "timeout_s": 300}
AP_ASKS = {
    "Tidy the agent notes": ("approval", AP_NOTES),
    "Clear the old caches": ("approval", AP_CACHES),
    "Rename the module": ("approval", {**AP_NOTES, "command": "<write to CLAUDE.md>", "timeout_s": 4,
                                       "targets": ["/synthetic/gimme/packages/parser/CLAUDE.md"]}),
    "Name the release": ("clarify", {"question": "Which name should the spring release carry?",
                                     "choices": ["Crocus", "Snowdrop", "Keep the version number"]}),
    "Draft the invitation": ("clarify", {"question": "Who is the invitation for?", "choices": []}),
}
AP_LABELS = {"once": "Approve", "session": "Allow for this chat", "always": "Always allow", "deny": "Deny"}


class ApprovalsLane:
    def __init__(self, fixture):
        self.fixture = fixture
        self.on = approvals_enabled()
        self.deadlines = {}
        self.settings = {"timeout_s": 60, "always_allowed": ["git push --force", "pip install *", "recursive delete"],
                         "protected_files": True, "protected_extra": [], "started_with_yolo": False, "managed": []}
        self.fixture.approval_mode = "off" if self.on else self.fixture.approval_mode
        if self.on:
            self.seed()

    # --- the lists -------------------------------------------------------------------------------
    def seed(self):
        rows = (
            ("ap-notes", "Update the agent notes", "Wants to write to AGENTS.md", "approval", 90,
             self.ask("ap-notes", "approval", AP_NOTES)),
            ("ap-build", "Free some disk space", "Recursive delete", "approval", 150,
             self.ask("ap-build", "approval", AP_CACHES)),
            ("ap-release", "Name the spring release", AP_ASKS["Name the release"][1]["question"], "clarify", 240,
             self.ask("ap-release", "clarify", AP_ASKS["Name the release"][1])),
            ("ap-caches", "Document the parser", "Write to CLAUDE.md",
             "approval_timeout", 900,
             {"kind": "answer", "session_id": "ap-caches", "choices": [], "prompt_id": "ap-caches-p"}),
            ("ap-docs", "Publish the docs site", "The turn ended before the upload finished", "stopped", 2400,
             {"kind": "review", "session_id": "ap-docs", "choices": []}),
            ("ap-summary", "Summarise the survey", "The summary is ready to read", None, 5400,
             {"kind": "review", "session_id": "ap-summary", "choices": []}),
        )
        lane = self.fixture.attention
        for sid, title, line, waiting, ago, ask in rows:
            running = waiting in ("approval", "clarify")
            lane.session(sid, title, [title, line], running=running)
            row = self.fixture.sessions[sid]
            row["project_id"] = "p_gimme"
            if running:
                row["prompts"] = [self.prompt(sid, waiting, 
                                              AP_ASKS["Name the release"][1] if waiting == "clarify"
                                              else AP_CACHES if sid == "ap-build" else AP_NOTES)]
            if waiting == "approval_timeout":
                row["missed_approval"] = self.missed(f"{sid}-p", AP_ASKS["Rename the module"][1])
            lane.rows[sid] = {
                "key": sid, "session_id": sid, "title": title, "kind": "task", "state": "needs_you",
                "project_id": "p_gimme", "line": line, "line_kind": "ask", "since": time.time() - ago, "ask": ask,
                "review": None, "waiting_on": waiting,
                "card": {"project_id": "p_gimme", "id": f"att-{sid}", "revision": 1, "status": "needs_you"}}

    def prompt(self, sid, kind, data):
        return {"kind": kind, "prompt_id": f"{sid}-p", "execution_generation": self.fixture.sessions[sid]["generation"],
                **data}

    def ask(self, sid, kind, data):
        return {"kind": kind, "session_id": sid, "prompt_id": f"{sid}-p", "execution_generation": 1,
                "command": data.get("command", ""), "multi_select": False, "free_text": False,
                "choices": [{"id": choice, "label": AP_LABELS.get(choice, choice)} for choice in data["choices"]]}

    @staticmethod
    def missed(prompt_id, data):
        return {"prompt_id": prompt_id, "at": time.time(),
                **{key: data[key] for key in ("command", "description", "targets", "why", "timeout_s") if key in data}}

    # --- a chat ----------------------------------------------------------------------------------
    def submit(self, sid, text):
        if not self.on:
            return False
        row = self.fixture.sessions[sid]
        row.pop("missed_approval", None)
        if text not in AP_ASKS:
            return False
        kind, data = AP_ASKS[text]
        prompt = {**self.prompt(sid, kind, data), "prompt_id": f"{sid}-{row['generation']}"}
        row["prompts"].append(prompt)
        if kind == "approval":
            self.deadlines[prompt["prompt_id"]] = (sid, time.monotonic() + data["timeout_s"])
        self.fixture.event(sid, f"{kind}.request", prompt)
        return True

    def settled(self, sid, prompt, outcome):
        self.fixture.sessions[sid]["prompts"].remove(prompt)
        self.deadlines.pop(prompt["prompt_id"], None)
        self.fixture.event(sid, f"{prompt['kind']}.settled", {
            "prompt_id": prompt["prompt_id"], "execution_generation": prompt["execution_generation"],
            **({"outcome": outcome} if outcome else {})})

    def tick(self):
        gap = self.fixture.quota_log_path.with_name("approvals-gap") if self.on else None
        if gap and gap.exists():
            # The open chat re-reads itself while its question still stands.
            sid = next(sid for sid, row in self.fixture.sessions.items()
                       if row["prompts"] and not sid.startswith("ap-"))
            gap.unlink()
            self.fixture.event(sid, "session.replay_gap", {})
        for prompt_id, (sid, deadline) in list(self.deadlines.items()):
            if time.monotonic() < deadline:
                continue
            row = self.fixture.sessions[sid]
            prompt = next(item for item in row["prompts"] if item["prompt_id"] == prompt_id)
            self.settled(sid, prompt, "timeout")
            row["missed_approval"] = self.missed(prompt_id, prompt)
            self.fixture.complete(sid, "The write was blocked: nobody approved it in time.")

    def respond(self, method, sid, p):
        row = self.fixture.sessions[sid]
        prompt = next((item for item in row["prompts"] if item["prompt_id"] == p["prompt_id"]), None)
        if prompt is None:
            return {"status": "already_resolved", "prompt_id": p["prompt_id"]}
        value = p["choice" if method == "approval.respond" else "answer"]
        approval = prompt["kind"] == "approval"
        self.settled(sid, prompt, ("denied" if value == "deny" else "approved") if approval else None)
        self.fixture.complete(sid, "Left it as it was." if value == "deny" else "Done.")
        return {"status": "resolved", "prompt_id": prompt["prompt_id"]}

    def settle_missed(self, p):
        if set(p) - {"session_id", "prompt_id", "action", "profile"} or p["action"] not in ("ask_again", "dismiss"):
            raise ValueError("invalid_params")
        sid = p["session_id"]
        row = self.fixture.sessions[sid]
        missed = row.get("missed_approval")
        if not missed or missed["prompt_id"] != p["prompt_id"]:
            return {"status": "already_handled"}
        del row["missed_approval"]
        self.fixture.attention.rows.pop(sid, None)
        if p["action"] == "dismiss":
            self.fixture.attention.changed()
            return {"status": "dismissed"}
        row.update(running=True, generation=row["generation"] + 1)
        self.fixture.event(sid, "message.start", {"text": "Please ask for it again.", "submission_id": "again"})
        prompt = {"kind": "approval", "execution_generation": row["generation"], "choices": ["once", "deny"],
                  **{key: value for key, value in missed.items() if key != "at"},
                  "timeout_s": 60, "prompt_id": f"{sid}-{row['generation']}"}
        row["prompts"].append(prompt)
        self.fixture.event(sid, "approval.request", prompt)
        self.fixture.attention.changed()
        return {"status": "asked"}

    def approval_settings(self, method, p):
        fault = self.fixture.quota_log_path.with_name("approvals-settings")
        fault = fault.read_text() if fault.exists() else ""
        if fault:
            error = ValueError("storage_unavailable")
            if fault == "older":
                error.rpc_error = {"code": -32601, "message": f"unknown method: {method}", "data": {"reason": "unknown_method"}}
            raise error
        if set(p) - ({"timeout_s", "revoke"} if method.endswith("update") else set()):
            raise ValueError("invalid_params")
        self.settings["timeout_s"] = p.get("timeout_s", self.settings["timeout_s"])
        self.settings["always_allowed"] = [entry for entry in self.settings["always_allowed"] if entry != p.get("revoke")]
        return {"mode": self.fixture.approval_mode, **self.settings}

    def request(self, method, p):
        if not self.on:
            return None
        if method == "session.resume" and self.fixture.sessions.get(p.get("session_id"), {}).get("prompts"):
            self.fixture.quota_log_path.with_name("approvals-stale-read").touch()
        if method in ("approval.respond", "clarify.respond"):
            return self.respond(method, p["session_id"], p)
        if method in ("approvals.settings", "approvals.settings.update"):
            return self.approval_settings(method, p)
        if method == "approval.missed":
            return self.settle_missed(p)
        if method == "session.active_list":
            return {"sessions": [{"session_key": sid, "waiting_on": row["waiting_on"]}
                                 for sid, row in self.fixture.attention.rows.items() if row.get("waiting_on")]}
        return None
