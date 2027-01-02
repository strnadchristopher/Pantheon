"""Synthetic attention feed (`home_attention`) for the native Oracle attention journey.

All content is synthetic. On only under PARITY_ORACLE_ATTENTION_ONLY=1 (which also turns on the
Oracle overview lane: Oracle's view needs `home-overview-v1`), where `home_attention` is announced in
`gateway.ready`. It speaks the wire contract of `gateway/session_home_attention.py`:
`home.attention`, `.dismiss`, `.fold` and `.answer`, the `home.attention.changed` push, and
`projects.board.act` merge / complete for its own synthetic cards (ids starting `att-`); the
live line rides `session.latest`.

Rows: two projects (Gimme, Finances) and chats outside any project, in every state: an approval
with its four choices, a question with choices, a free-text question, a pull request ready to
merge (checks passing), one with checks failing, finished work waiting for review (with a file to
review), working sessions (a task, a Project Manager, one of Oracle's threads), finished chats and a finished task that never had one.

Flag files beside the private quota log steer it: `attention-refuse` (refuse the next action),
`attention-latest` (stream three `session.latest` lines for the running task, then push a change),
`attention-progress` (`session.progress` for four running rows: a download, counted installs, thinking, gone quiet),
`attention-new` (a new question arrives), `attention-fail` (while it exists every read fails, a change is
pushed each second, and the read times go to `attention-failed-reads.json`),
`attention-empty` (nothing to show), `attention-many` (200 working chats).
"""
import json
import os
import time

ORACLE_HOME = "fixture-shared-home"
ATT_GIMME, ATT_FIN = "p_gimme", "p_fin"
ATT_LONG = ("Investigate why the nightly export to the shared drive keeps timing out on large "
        "spreadsheets and propose a fix that does not need a bigger machine")
Q3_FILE = "/synthetic/finances/reports/q3-summary.md"
ATT_LATEST = ["Reading settings.rs", "Editing settings.rs", "Running tests"]


def attention_enabled():
    # The approvals journey shows its own rows through this lane (`approvals_fixture.py`).
    return "1" in (os.environ.get("PARITY_ORACLE_ATTENTION_ONLY"), os.environ.get("PARITY_APPROVALS_ONLY"),
                   os.environ.get("PARITY_SCROLLBAR_ONLY"), os.environ.get("PARITY_SIDEBAR_GOALS_ONLY"))


def att_row(key, title, kind, state, line, line_kind, ago, project=None, ask=None, review=None, card=None):
    return {"key": key, "session_id": None if key.startswith("card:") else key, "title": title, "kind": kind,
            "state": state, "project_id": project, "line": line, "line_kind": line_kind,
            "since": time.time() - ago, "ask": ask, "review": review, "card": card}


def att_approval(sid):
    return {"kind": "approval", "session_id": sid, "prompt_id": f"{sid}-p1", "execution_generation": 2,
            "command": "rm -rf build/cache", "multi_select": False, "free_text": False,
            "choices": [{"id": "once", "label": "Approve"}, {"id": "session", "label": "Allow for this chat"},
                        {"id": "always", "label": "Always allow"}, {"id": "deny", "label": "Deny"}]}


def att_clarify(sid, choices, free=False):
    return {"kind": "clarify", "session_id": sid, "prompt_id": f"{sid}-q1", "execution_generation": 1,
            "command": "", "multi_select": False, "free_text": free,
            "choices": [{"id": choice, "label": choice} for choice in choices]}


def att_merge(sid, number, checks, mergeable):
    return {"kind": "merge", "session_id": sid, "choices": [{"id": "merge", "label": "Merge"}],
            "pr": {"number": number, "url": f"https://example.invalid/gimme/pull/{number}", "repo": "example/gimme",
                   "base": "main", "head_sha": f"{number}abc", "mergeable": mergeable, "checks": checks,
                   "detail": f"checks: {checks}"}}


def work_feed(lane, rows):
    """`work` and `headline` as `gateway/work.py` says them, for the lane's rows."""
    order = {"needs_you": 0, "running": 1, "review": 2, "done": 3}
    names = {pid: project["name"] for pid, project in lane.fixture.projects.items()}
    asks = {}
    for row in sorted(rows, key=lambda row: row["since"]):
        state = "review" if row["state"] == "done" and row["key"] not in lane.work["seen"] else row["state"]
        key = f"goal:{row['project_id']}:{row['goal']}" if row.get("goal") else row["key"]
        asks.setdefault(key, []).append({"state": state, "row": {**row, "dismissible": row["state"] == "done"}})
    items = []
    for key, parts in asks.items():
        lead = min(parts, key=lambda part: (order[part["state"]], -part["row"]["since"]))
        row = lead["row"]
        said = lane.work["asks"].get(row.get("goal") or row["key"], {})
        finished = lead["state"] in ("review", "done")
        items.append({"id": key, "title": row.get("goal") or row["title"], "project_id": row["project_id"],
                      "project_name": names.get(row["project_id"]), "state": lead["state"],
                      "line": said.get("summary") if finished and said.get("summary") else row["line"],
                      "line_kind": row["line_kind"], "since": row["since"], "lead": row["key"],
                      "session_id": row["session_id"], "asked": said.get("asked"), "asked_at": None, "parts": parts,
                      "kind": said.get("kind") if finished else None, "how": said.get("how", "") if finished else "",
                      "delivered": said.get("delivered", []) if finished else []})
    items += lane.work["planning"]
    items.sort(key=lambda item: (order[item["state"]], -item["since"]))
    count = [sum(item["state"] == state for item in items) for state in order]
    words = ("needs you" if count[0] == 1 else "need you", "in progress", "ready to review")
    return {"work": items, "headline": " · ".join(f"{n} {word}" for n, word in zip(count, words) if n)
            or "Nothing in progress"}


class OracleAttentionLane:
    def __init__(self, fixture, write):
        self.fixture, self.write = fixture, write
        self.on = attention_enabled()
        self.rows = {}
        self.collapsed = set()
        self.dismissed = {}
        self.answers = []
        self.failed = []
        self.pushed = 0.0
        self.revision = 0
        self.streaming = []
        self.work = None  # the asks lane (`sidebar_groups_fixture.seed_goals`): what was asked, and what was seen
        if self.on and "1" not in (os.environ.get("PARITY_APPROVALS_ONLY"), os.environ.get("PARITY_SIDEBAR_GOALS_ONLY")):
            self.seed()

    def features(self):
        return ["home_attention", *(["work"] if self.work else [])] if self.on else []

    def flag(self, name):
        log = self.fixture.quota_log_path
        path = log.with_name(name) if log else None
        if path is None or not path.exists():
            return False
        path.unlink()
        return True

    def held(self, name):
        log = self.fixture.quota_log_path
        return bool(log) and log.with_name(name).exists()

    def session(self, sid, title, words, running=False):
        self.fixture.sessions[sid] = {
            "title": title, "running": running, "seq": 0, "generation": 1 if running else 0, "prompts": [],
            "model": "mock-model", "messages": [{"role": "user", "content": words[0]},
                                                {"role": "assistant", "content": words[1]}]}

    def add(self, row):
        self.rows[row["key"]] = row
        if row["session_id"] and row["session_id"] not in self.fixture.sessions:
            self.session(row["session_id"], row["title"], [row["title"], row["line"]],
                         running=row["state"] == "running")

    def seed(self):
        def card(cid, status):
            return {"project_id": ATT_FIN if cid == "att-q3" else ATT_GIMME, "id": cid, "revision": 3,
                    "status": status}
        for row in (
            att_row("att-cache", "Clean the build cache", "task", "needs_you", "Wants to run rm -rf build/cache",
                 "ask", 240, ATT_GIMME, ask=att_approval("att-cache"), card=card("att-c-cache", "running")),
            att_row("att-export", "Add the export button", "task", "needs_you", "PR #41 is ready to merge", "ask", 900,
                 ATT_GIMME, ask=att_merge("att-export", 41, "passing", True), card=card("att-export", "pr_open"),
                 review={"kind": "pr", "target": "https://example.invalid/gimme/pull/41", "label": "PR #41"}),
            att_row("att-login", "Fix the flaky login test", "task", "needs_you", "PR #43 · checks failing", "ask", 1500,
                 ATT_GIMME, ask=att_merge("att-login", 43, "failing", False), card=card("att-login", "pr_open"),
                 review={"kind": "pr", "target": "https://example.invalid/gimme/pull/43", "label": "PR #43"}),
            att_row("att-q3", "Write the Q3 summary", "task", "needs_you",
                 "Finished, wants review: the summary is in reports/q3-summary.md", "ask", 3700, ATT_FIN,
                 ask={"kind": "review", "session_id": "att-q3", "choices": []}, card=card("att-q3", "needs_you"),
                 review={"kind": "artifact", "target": Q3_FILE, "label": "q3-summary.md"}),
            att_row("att-offsite", "Plan the offsite", "chat", "needs_you",
                 "Two venues hold Friday. Which day should I book, Friday or Saturday?", "ask", 120,
                 ask=att_clarify("att-offsite", ["Friday", "Saturday"])),
            att_row("att-photos", "Rename the holiday photos", "chat", "needs_you",
                 "What naming pattern should I use for the 312 photos?", "ask", 60,
                 ask=att_clarify("att-photos", [], free=True)),
            att_row("att-settings", "Polish the settings page", "task", "running", "Reading settings.rs", "action", 420,
                 ATT_GIMME, card=card("att-settings", "running")),
            att_row("pm-p_gimme", "Gimme", "manager", "running", "Thinking", "thinking", 30, ATT_GIMME),
            att_row("att-newsletter", "Draft the March newsletter", "thread", "running", "Searching the web", "action",
                 600),
            att_row("att-export-long", ATT_LONG, "chat", "running", "Running the export against a 40 MB sample", "action",
                 1900),
            att_row("att-reconcile", "Reconcile November", "task", "done",
                 "Matched 214 transactions; two still need receipts.", "summary", 5400, ATT_FIN,
                 card=card("att-reconcile", "done")),
            att_row("card:att-paper", "Order printer paper", "task", "done", "Finished", "summary", 6300, ATT_GIMME,
                 card=card("att-paper", "done")),
            att_row("att-standup", "Summarise the standup", "chat", "done",
                 "Three blockers, all owned. Notes are in the team doc.", "summary", 7200),
        ):
            self.add(row)
        self.session("att-q3", "Write the Q3 summary",
                      ["Write the Q3 summary", "The summary is ready for your review."])
        self.fixture.sessions["att-q3"]["messages"].insert(
            1, {"role": "tool", "name": "write_file", "content": f"MEDIA:{Q3_FILE}"})

    # --- the feed --------------------------------------------------------------------------------
    def feed(self):
        if self.held("attention-empty"):
            return {"revision": "empty", "groups": [
                {"key": key, "label": label, "count": 0, "collapsed": key in self.collapsed, "projects": []}
                for key, label in (("needs_you", "Needs You"), ("running", "In Progress"), ("done", "Done"))]}
        names = {pid: project["name"] for pid, project in self.fixture.projects.items()}
        rows = [dict(row) for row in self.rows.values()
                if not (row["state"] == "done" and self.dismissed.get(row["key"], -1) >= row["since"])]
        groups = []
        for key, label in (("needs_you", "Needs You"), ("running", "In Progress"), ("done", "Done")):
            members = sorted((row for row in rows if row["state"] == key),
                             key=lambda row: (-row["since"], row["key"]))
            by_project = {}
            for row in members:
                row["dismissible"] = key == "done"
                by_project.setdefault(row["project_id"], []).append(row)
            order = sorted(by_project, key=lambda pid: (pid is None, (names.get(pid) or "").lower()))
            groups.append({"key": key, "label": label, "count": len(members), "collapsed": key in self.collapsed,
                           "projects": [{"key": f"{key}:{pid or ''}", "project_id": pid,
                                         "name": names.get(pid) or "No project", "count": len(by_project[pid]),
                                         "collapsed": f"{key}:{pid or ''}" in self.collapsed,
                                         "rows": by_project[pid]} for pid in order]})
        return {"revision": f"r{self.revision}", "groups": groups}

    def changed(self):
        self.revision += 1
        self.write({"jsonrpc": "2.0", "method": "event", "params": {
            "type": "home.attention.changed", "session_id": "",
            "payload": {"profile_id": "synthetic-profile", "at": time.time()}}})

    # --- actions ---------------------------------------------------------------------------------
    def refuse(self):
        if self.flag("attention-refuse"):
            raise ValueError("revision_conflict")

    def answer(self, p):
        if set(p) - {"session_id", "execution_generation", "prompt_id", "kind", "choice", "answer", "profile"} \
                or p.get("kind") not in {"approval", "clarify"}:
            raise ValueError("invalid_params")
        row = self.rows.get(p.get("session_id"))
        ask = (row or {}).get("ask") or {}
        if not row or ask.get("prompt_id") != p.get("prompt_id"):
            return {"status": "already_resolved", "prompt_id": p.get("prompt_id")}
        self.refuse()
        picked = p.get("choice") if p["kind"] == "approval" else p.get("answer")
        self.answers.append([row["key"], picked])
        log = self.fixture.quota_log_path
        if log:
            log.with_name("attention-answers.json").write_text(json.dumps(self.answers), encoding="utf-8")
        row.update(state="running", ask=None, line_kind="action", since=time.time(),
                   line="Told the chat no" if picked == "deny" else
                   f"Running {ask.get('command')}" if p["kind"] == "approval" else f"Booking {picked}")
        self.changed()
        return {"status": "resolved", "prompt_id": p["prompt_id"]}

    def act(self, p):
        row = next((row for row in self.rows.values() if (row.get("card") or {}).get("id") == p.get("id")), None)
        if row is None:
            return None
        self.refuse()
        card = row["card"]
        if p.get("revision") != card["revision"]:
            raise ValueError("revision_conflict")
        if p.get("action") == "merge":
            pr = (row.get("ask") or {}).get("pr") or {}
            if not pr.get("mergeable") or p.get("expected_head_sha") != pr.get("head_sha") \
                    or p.get("expected_base") != pr.get("base"):
                raise ValueError("revision_conflict")
            line = f"Added the export button · Merged PR #{pr['number']}"
        elif p.get("action") == "complete":
            line = "Reviewed and marked done"
        else:
            raise ValueError("invalid_params")
        card.update(revision=card["revision"] + 1, status="done")
        row.update(state="done", ask=None, review=None, line=line, line_kind="summary", since=time.time())
        self.changed()
        return {"card": {**card, "title": row["title"], "body": row["title"], "status": "done",
                         "session_id": row["session_id"], "created_at": row["since"], "moved_at": row["since"]}}

    def cards(self, pid):
        """The project's board: the card behind each of its attention rows."""
        return [{"id": row["card"]["id"], "project_id": pid, "session_id": row["session_id"], "title": row["title"],
                 "body": row["title"], "status": row["card"]["status"], "revision": row["card"]["revision"],
                 "detail": row["line"], "waiting_on": row.get("waiting_on"), "model": None, "pr": None, "created_at": int(row["since"]),
                 "moved_at": int(row["since"]), "dismissed_at": None, "attachments": []}
                for row in self.rows.values() if (row.get("card") or {}).get("project_id") == pid]

    def request(self, method, p):
        if not self.on:
            return None
        if method == "projects.board.list" and p.get("project_id") in (ATT_GIMME, ATT_FIN):
            return {"cards": self.cards(p["project_id"])}
        if method == "home.attention":
            if set(p) - {"if_none_match", "work", "profile"} or p.get("work") and not self.work:
                raise ValueError("invalid_params")
            if self.held("attention-fail"):
                self.failed.append(time.time())
                self.fixture.quota_log_path.with_name("attention-failed-reads.json").write_text(
                    json.dumps(self.failed), encoding="utf-8")
                raise ValueError("Synthetic attention read failed")
            feed = self.feed()
            if p.get("if_none_match") == feed["revision"]:
                return {"revision": feed["revision"], "groups": [], "not_modified": True}
            if p.get("work"):
                feed.update(work_feed(self, [row for group in feed["groups"] for project in group["projects"]
                                             for row in project["rows"]]))
            return feed
        if method == "home.attention.review" and self.work:
            self.refuse()
            for item in work_feed(self, list(self.rows.values()))["work"]:
                if item["id"] in p["ids"]:
                    self.work["seen"].update(part["row"]["key"] for part in item["parts"])
            self.changed()
            return {"reviewed": len(p["ids"])}
        if method == "home.attention.answer":
            return self.answer(p)
        if method == "home.attention.dismiss":
            rows = p.get("rows")
            if not isinstance(rows, list) or not rows or any(set(row) != {"key", "since"} for row in rows):
                raise ValueError("invalid_params")
            self.refuse()
            for row in rows:
                self.dismissed[row["key"]] = max(self.dismissed.get(row["key"], 0), row["since"])
            self.changed()
            return {"dismissed": len(rows)}
        if method == "home.attention.fold":
            if not isinstance(p.get("key"), str) or not isinstance(p.get("collapsed"), bool):
                raise ValueError("invalid_params")
            (self.collapsed.add if p["collapsed"] else self.collapsed.discard)(p["key"])
            self.changed()
            return {"key": p["key"], "collapsed": p["collapsed"]}
        if method == "projects.board.act" and str(p.get("id", "")).startswith("att-"):
            return self.act(p)
        return None

    def latest(self, sid, line):
        self.write({"jsonrpc": "2.0", "method": "event", "params": {
            "type": "session.latest", "session_id": sid,
            "payload": {"session_id": sid, "latest": line, "latest_kind": "action", "at": time.time()}}})

    def progress(self):
        now = time.time()
        base = {"action": "", "command": "", "started_at": now - 90, "active_at": now, "bar": None, "steps": None,
                "usual": None, "quiet": False, "checking": False}
        bar = {"unit": "bytes", "done": 7.4e9, "total": 12e9, "rate": 19e6, "left": 240.0, "each": None, "at": now}
        for sid, said in (
            ("att-settings", {"action": "Downloading a model", "command": "hf download example/model model.gguf",
                              "bar": bar, "steps": {"done": 1, "running": 1, "total": 5, "each": None}}),
            ("att-newsletter", {"action": "Installing mods", "command": "./install-mods.sh",
                                "bar": {**bar, "unit": "items", "done": 4, "total": 6, "rate": None, "left": None,
                                        "each": [120.0, 240.0]}}),
            ("pm-p_gimme", {}),
            ("att-export-long", {"action": "Running the export", "command": "make export", "active_at": now - 620,
                                 "quiet": True, "checking": True})):
            if said.get("action"):
                self.latest(sid, said["action"])
            self.write({"jsonrpc": "2.0", "method": "event", "params": {
                "type": "session.progress", "session_id": sid,
                "payload": {"session_id": sid, "progress": {**base, **said}}}})

    def say(self, *messages):
        """Rows added to Oracle's conversation: (role, text, project note or None)."""
        for role, text, note in messages:
            meta = {"home_project": {"project": ATT_GIMME, "name": "Gimme", "manager_session": "pm-p_gimme",
                                     "session": "att-settings", "title": "Polish the settings page", **note}} if note else {}
            self.fixture.sessions[ORACLE_HOME]["messages"].append(self.fixture.oracle.row(role, text, **meta))
        self.fixture.event(ORACLE_HOME, "session.updated", {"transcript_changed": True})

    def card_tick(self):
        """A handoff: sent, then a question that repeats its note."""
        settings = self.rows.get("att-settings")  # the approvals journey seeds its own rows
        again = {"kind": "needs_you", "line": "Polish the settings page: Which accent should it use?"}
        if self.flag("attention-card"):
            self.say(("user", "Polish the settings page in Gimme.", None),
                     ("assistant", "Gotcha, sent this to Gimme.", None),
                     ("assistant", "Gimme: Started.", {"kind": "reply", "line": "Started @session:att-settings."}))
        if self.flag("attention-card-asks"):
            settings.update(state="needs_you", line="Which accent should it use, blue or green? Blue matches the rest of the app, and green stands out more on the dark theme.", line_kind="ask",
                            since=time.time())
            self.changed()
            self.say(("assistant", "Gimme: " + again["line"], again),
                     ("assistant", "@session:att-settings needs you: pick blue or green for the accent.", None))

    def tick(self):
        if not self.on:
            return
        self.card_tick()
        if self.held("attention-fail") and time.time() - self.pushed >= 1:
            self.pushed = time.time()
            self.changed()
        if self.flag("attention-latest"):
            # Three lines in a burst: the panel paints the last, at most a few times a second.
            for line in ATT_LATEST:
                self.latest("att-settings", line)
            self.rows["att-settings"]["line"] = ATT_LATEST[-1]
        if self.flag("attention-progress"):
            self.progress()
        if self.flag("attention-new"):
            self.add(att_row("att-budget", "Set the travel budget", "chat", "needs_you",
                          "How much should each person get for travel?", "ask", 0,
                          ask=att_clarify("att-budget", ["€300", "€500", "€800"])))
            deploy = att_approval("att-deploy")
            deploy["command"] = "fly deploy --app staging"
            self.add(att_row("att-deploy", "Deploy the staging build", "task", "needs_you",
                             "Wants to run fly deploy --app staging", "ask", 0, ATT_GIMME, ask=deploy))
            self.changed()
        if self.flag("attention-elsewhere"):
            # Answered in the chat while the panel still shows the question (no push yet).
            self.rows["att-budget"].update(state="running", ask=None, line="Booking €500 per person",
                                           line_kind="action", since=time.time())
        if self.flag("attention-many"):
            for index in range(200):
                self.add(att_row(f"att-many-{index:03d}", f"Synthetic job {index:03d}", "chat", "running",
                              f"Step {index} of a long synthetic run", "action", 60 + index))
            self.changed()
        if self.flag("attention-person-ask"):
            ask = att_clarify("att-person", ["Blue", "Green"], free=True)
            self.add(att_row("att-person", "Pick the accent", "chat", "needs_you", "Which accent should ship?", "ask", 0,
                             ask={**ask, "prompt_id": "ask:att-person"}))
            self.changed()
        if self.flag("attention-person-gone"):
            self.rows.pop("att-person")
            self.changed()
        if self.flag("attention-change"):
            self.changed()
