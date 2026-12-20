"""Synthetic project boards (`projects.board.*`) for the native board journey.

All content is synthetic. A fake routing agent moves cards one step per board
read; a fake pull request waits for an explicit merge. Flag files beside the
private quota log steer it: `board-save-hold` (hold saves), `board-save-fail`
(refuse the next save), `board-pr-push` (new commits on open PRs) and
`board-external-merge` (PRs merged elsewhere). Board state persists beside the
quota log so a relaunch with the same private directory keeps it.
`board-session-title` contains a JSON session_id/title pair for a session rename.
"""
import base64
import json
import os
import time
import uuid

BOARD_STATUSES = ("todo", "triage", "running", "needs_you", "pr_open", "done")
BOARD_PR_MODES = ("inherit", "on", "off")


def board_title(body):
    line = next((line.strip() for line in body.splitlines() if line.strip()), "")
    line = line.lstrip("#").strip()
    return line[:80] + ("…" if len(line) > 80 else "")


class ProjectBoardLane:
    def __init__(self, fixture):
        self.fixture = fixture
        self.cards = {}
        self.order = []
        self.open_prs = True
        self.settings = {}
        self.next_pr = 43
        # The project view journey shows the same seeded board beside its Project Manager, and
        # Oracle's overview counts it.
        if not self.load() and "1" in (os.environ.get("PARITY_PROJECT_BOARD_ONLY"),
                                       os.environ.get("PARITY_CARD_REFS_ONLY"),
                                       os.environ.get("PARITY_PROJECT_MANAGER_ONLY"),
                                       os.environ.get("PARITY_ORACLE_OVERVIEW_ONLY")):
            self.seed()

    # --- state -------------------------------------------------------------------
    @property
    def path(self):
        log = self.fixture.quota_log_path
        return log.with_name("project-board.json") if log else None

    @property
    def calls_path(self):
        log = self.fixture.quota_log_path
        return log.with_name("project-board-calls.jsonl") if log else None

    def flag(self, name, consume=False):
        if not self.fixture.quota_log_path:
            return False
        path = self.fixture.quota_log_path.with_name(name)
        if not path.exists():
            return False
        if consume:
            path.unlink()
        return True

    def load(self):
        if not self.path or not self.path.is_file():
            return False
        state = json.loads(self.path.read_text(encoding="utf-8"))
        self.cards, self.order = state["cards"], state["order"]
        self.open_prs, self.settings, self.next_pr = state["open_prs"], state["settings"], state["next_pr"]
        for sid, row in state["sessions"].items():
            self.fixture.sessions.setdefault(sid, row)
        return True

    def save(self):
        if not self.path:
            return
        sessions = {card["session_id"]: self.fixture.sessions[card["session_id"]]
                    for card in self.cards.values()
                    if card.get("session_id") in self.fixture.sessions}
        temp = self.path.with_suffix(".writing")
        temp.write_text(json.dumps({"cards": self.cards, "order": self.order, "open_prs": self.open_prs,
                                    "settings": self.settings, "next_pr": self.next_pr,
                                    "sessions": sessions}), encoding="utf-8")
        temp.replace(self.path)

    def record(self, method, params):
        if self.calls_path:
            with open(self.calls_path, "a", encoding="utf-8") as calls:
                calls.write(json.dumps({"method": method, "params": params}) + "\n")

    def project_settings(self, pid):
        return self.settings.setdefault(pid, {"repo": "", "base_branch": "", "pr_mode": "inherit", "quick_check": ""})

    def opens_prs(self, pid):
        settings = self.project_settings(pid)
        mode = settings["pr_mode"]
        return bool(settings["repo"]) and (mode == "on" or (mode == "inherit" and self.open_prs))

    def session(self, sid, title, pid, messages, running=False, prompts=()):
        self.fixture.sessions[sid] = {"title": title, "messages": list(messages), "running": running,
                                      "seq": 0, "generation": 1 if running else 0, "prompts": list(prompts),
                                      "model": "mock-model", "project_id": pid}
        return sid

    def card(self, pid, title, body, status, session_id=None, detail=None, pr=None, age=600):
        cid = "card-" + uuid.uuid4().hex[:10]
        at = int(time.time()) - age
        self.cards[cid] = {"id": cid, "project_id": pid, "session_id": session_id, "title": title, "body": body,
                           "status": status, "revision": 1, "detail": detail,
                           "model": "mock-model" if session_id else None, "pr": pr,
                           "created_at": at - 86_400, "moved_at": at, "dismissed_at": None}
        self.order.append(cid)
        return self.cards[cid]

    def seed(self):
        pid = "p_gimme"
        if pid not in self.fixture.projects:
            return
        self.project_settings(pid).update(repo="acme/gimme", base_branch="main")
        self.card(pid, "Write release notes", "Write release notes\nCover the new board and the faster sidebar.", "todo")
        self.card(pid, "Plan the onboarding tour", "Plan the onboarding tour", "todo")
        login = self.session("board-login", "Fix the login timeout", pid, [
            {"role": "user", "content": "Fix the login timeout"},
            {"role": "assistant", "content": "Reading the session handler now."}], running=True)
        # Seeded work stays where it is until the person moves it (or `board-finish` names it).
        login_card = self.card(pid, "Fix the login timeout", "Fix the login timeout", "running", login)
        login_card.update(hold=True, activity="terminal · cargo test -p auth")
        cache = self.session("board-cache", "Tune the cache", pid, [
            {"role": "user", "content": "Tune the cache"},
            {"role": "assistant", "content": "Measuring the hit rate first."}], running=True)
        self.card(pid, "Tune the cache", "Tune the cache", "running", cache).update(
            hold=True, activity="read file · src/cache/policy.rs")
        question = {"kind": "clarify", "prompt_id": "board-icons-question", "question": "Which icon set should ship?",
                    "choices": ["Outline", "Filled"], "execution_generation": 1}
        icons = self.session("board-icons", "Choose the icon set", pid, [
            {"role": "user", "content": "Choose the icon set for the release"},
            {"role": "assistant", "content": "Both sets are ready. One question first."}], running=True,
            prompts=[question])
        self.card(pid, "Choose the icon set", "Choose the icon set for the release", "needs_you", icons,
                  detail="Which icon set should ship?")
        # A finished result waiting to be read: only the person (Mark done) or the agent declares it done.
        research = self.session("board-research", "Research icon licensing", pid, [
            {"role": "user", "content": "Research icon licensing"},
            {"role": "assistant", "content": "Report ready: both icon sets are MIT licensed."}])
        self.card(pid, "Research icon licensing", "Research icon licensing", "needs_you", research,
                  detail="Report ready: both icon sets are MIT licensed.")["waits"] = True
        theme = self.session("board-theme", "Add dark theme tokens", pid, [
            {"role": "user", "content": "Add dark theme tokens"},
            {"role": "assistant", "content": "Opened pull request #42 with the dark theme tokens."}])
        self.card(pid, "Add dark theme tokens", "Add dark theme tokens", "pr_open", theme, detail="2 checks passed",
                  pr={"number": 42, "url": "https://example.invalid/acme/gimme/pull/42", "repo": "acme/gimme",
                      "base": "main", "head_sha": "c0ffee1234567890", "mergeable": True, "detail": "2 checks passed"})
        ci = self.session("board-ci", "Set up CI", pid, [
            {"role": "user", "content": "Set up CI"}, {"role": "assistant", "content": "CI runs on every push now."}])
        self.card(pid, "Set up CI", "Set up CI", "done", ci, detail="CI runs on every push", age=3 * 86_400)
        # Stored before the gateway stripped silence markers: the card must not show it.
        nightly = self.session("board-nightly", "Nightly dependency check", pid, [
            {"role": "user", "content": "Check dependencies"}, {"role": "assistant", "content": "[SILENT] nothing new"}])
        self.card(pid, "Nightly dependency check", "Nightly dependency check", "done", nightly,
                  detail="[SILENT] nothing new", age=2 * 86_400)
        self.save()

    def shown(self, card):
        shown = {key: card[key] for key in ("id", "project_id", "session_id", "title", "body", "status",
                                          "revision", "detail", "model", "pr", "created_at", "moved_at",
                                          "dismissed_at")}
        shown["attachments"] = list(card.get("attachments") or [])
        session = self.fixture.sessions.get(card["session_id"])
        if card["status"] != "todo" and session and (session.get("title") or "").strip():
            shown["title"] = session["title"]
        # The gateway projects an In Progress card's latest step; it is never stored.
        if card["status"] == "running" and card.get("activity"):
            shown["activity"] = card["activity"]
        return shown

    def bump(self, card, **changes):
        if changes.get("status", card["status"]) != card["status"]:
            changes.update(moved_at=int(time.time()), dismissed_at=None)
        card.update(changes)
        card["revision"] += 1
        return card

    # --- the routing agent ----------------------------------------------------------
    def advance(self, pid):
        """One step per board read: triage starts a chat, a run settles."""
        for cid in list(self.order):
            card = self.cards[cid]
            if card["project_id"] != pid:
                continue
            sid = card.get("session_id")
            row = self.fixture.sessions.get(sid) if sid else None
            if card["status"] == "triage":
                if self.flag("board-triage-hold"):
                    continue
                if row is None:
                    sid = self.session("board-chat-" + cid[5:], card["title"], pid,
                                       [{"role": "user", "content": card["body"]}], running=True)
                else:
                    row.pop("board_shelved", None)
                    row["messages"].append({"role": "user", "content": "Continue."})
                    row.update(running=True, generation=row["generation"] + 1)
                    self.fixture.event(sid, "message.start", {"text": "Continue."})
                self.bump(card, status="running", session_id=sid, model="mock-model", detail=None)
            elif (card["status"] == "running" and row is not None and not card.get("hold")
                  and not self.flag("board-run-hold")):
                text = card["body"].casefold()
                if "question" in text and not card.get("asked"):
                    prompt = {"kind": "clarify", "prompt_id": "board-q-" + cid, "question": "Which option should I use?",
                              "choices": ["First", "Second"], "execution_generation": row["generation"]}
                    row["prompts"].append(prompt)
                    self.fixture.event(sid, "clarify.request", prompt)
                    self.bump(card, status="needs_you", detail=prompt["question"], asked=True)
                elif "fail" in text and not card.get("failed"):
                    self.fixture.complete(sid, "Two tests failed.")
                    self.bump(card, status="needs_you", detail="Tests failed: 2 failing", failed=True)
                else:
                    self.settle(card, row)
            elif card["status"] == "needs_you" and row is not None and not row["prompts"] and not row["running"] \
                    and not card.get("waits") \
                    and not (card.get("failed") and card["detail"] and card["detail"].startswith("Tests failed")):
                self.settle(card, row)

    def settle(self, card, row):
        sid = card["session_id"]
        if self.opens_prs(card["project_id"]):
            settings = self.project_settings(card["project_id"])
            number, self.next_pr = self.next_pr, self.next_pr + 1
            if row["running"]:
                self.fixture.complete(sid, f"Opened pull request #{number}.")
            pr = {"number": number, "url": f"https://example.invalid/{settings['repo']}/pull/{number}",
                  "repo": settings["repo"], "base": settings["base_branch"] or "main",
                  "head_sha": uuid.uuid4().hex[:16], "mergeable": True, "detail": "Checks passed"}
            self.bump(card, status="pr_open", pr=pr, detail="Checks passed")
        else:
            # A clean finish without a pull request waits for the person to read it (Mark done).
            if row["running"]:
                self.fixture.complete(sid, "Edited directly: " + card["title"])
            self.bump(card, status="needs_you", detail="Edited directly: " + card["title"], waits=True)

    def outside_changes(self):
        # `board-finish` (a JSON list of titles): the agent finishes those held runs; the result
        # waits in Needs You for the person to read.
        if self.flag("board-finish"):
            path = self.fixture.quota_log_path.with_name("board-finish")
            titles = set(json.loads(path.read_text(encoding="utf-8-sig")))
            path.unlink()
            for card in self.cards.values():
                if card["status"] == "running" and card["title"] in titles:
                    row = self.fixture.sessions.get(card["session_id"])
                    if row is not None and row["running"]:
                        self.fixture.complete(card["session_id"], "Done: " + card["title"])
                    self.bump(card, status="needs_you", detail="Done: " + card["title"], waits=True, hold=False)
        if self.flag("board-session-title"):
            path = self.fixture.quota_log_path.with_name("board-session-title")
            change = json.loads(path.read_text(encoding="utf-8-sig"))
            self.fixture.sessions[change["session_id"]]["title"] = change["title"]
            path.unlink()
        push, merged = self.flag("board-pr-push", True), self.flag("board-external-merge", True)
        for card in self.cards.values():
            if card["status"] != "pr_open" or not card.get("pr"):
                continue
            if push:
                pr = dict(card["pr"], head_sha=uuid.uuid4().hex[:16], detail="New commits · checks running")
                self.bump(card, pr=pr, detail=pr["detail"])
            if merged:
                self.bump(card, status="done", pr=dict(card["pr"], detail="Merged on GitHub"),
                          detail="Merged on GitHub")

    # --- requests ------------------------------------------------------------------
    def request(self, method, p):
        if not method.startswith("projects.board.") or not getattr(self.fixture, "r5_on", False):
            return None
        if not getattr(self.fixture, "board_on", True):
            raise ValueError("unsupported_request")
        self.record(method, p)
        handler = {"projects.board.list": self.list, "projects.board.save": self.save_card,
                   "projects.board.act": self.act, "projects.board.settings": self.read_settings,
                   "projects.board.configure": self.configure, "projects.board.delete": self.delete,
                   "projects.board.attach": self.attach, "projects.board.detach": self.detach}.get(method)
        if handler is None:
            raise ValueError("unsupported_request")
        result = handler(p)
        self.save()
        return result

    def project(self, p):
        pid = p.get("project_id")
        if pid not in self.fixture.projects:
            raise ValueError("not_found")
        return pid

    def list(self, p):
        pid = self.project(p)
        self.outside_changes()
        self.advance(pid)
        return {"cards": [self.shown(self.cards[cid]) for cid in reversed(self.order)
                          if self.cards[cid]["project_id"] == pid and not self.cards[cid].get("dismissed_at")]}

    def save_card(self, p):
        pid = self.project(p)
        deadline = time.monotonic() + 20
        while self.flag("board-save-hold") and time.monotonic() < deadline:
            time.sleep(0.02)
        if self.flag("board-save-fail", True):
            raise ValueError("Synthetic save failed")
        body = p.get("body")
        if not isinstance(body, str) or not body.strip():
            raise ValueError("invalid_params")
        cid = p.get("id")
        card = self.cards.get(cid)
        if "revision" not in p:
            if card is not None:
                if card["project_id"] == pid and card["body"] == body:
                    return {"card": self.shown(card)}
                raise ValueError("stale_revision")
            card = {"id": cid, "project_id": pid, "session_id": None, "title": board_title(body), "body": body,
                    "status": "todo", "revision": 1, "detail": None, "model": None, "pr": None,
                    "created_at": int(time.time()), "moved_at": int(time.time()), "dismissed_at": None}
            self.cards[cid] = card
            self.order.append(cid)
            return {"card": self.shown(card)}
        if card is None or card["project_id"] != pid or card["revision"] != p["revision"]:
            raise ValueError("stale_revision")
        if card["status"] != "todo":
            raise ValueError("not_editable")
        return {"card": self.shown(self.bump(card, body=body, title=board_title(body)))}

    def attach(self, p):
        """A To Do card keeps files until Start hands them to its chat."""
        pid = self.project(p)
        card = self.cards.get(p.get("id"))
        if card is None or card["project_id"] != pid or card["status"] != "todo":
            raise ValueError("not_editable")
        size = len(base64.b64decode(p.get("content_base64") or "", validate=True))
        name = os.path.basename(str(p.get("name") or "")) or "attachment"
        kind = "image" if name.lower().endswith((".png", ".jpg", ".jpeg", ".gif", ".webp")) else "file"
        card.setdefault("attachments", []).append({"id": uuid.uuid4().hex, "name": name, "kind": kind, "size": size})
        return {"card": self.shown(card)}

    def detach(self, p):
        pid = self.project(p)
        card = self.cards.get(p.get("id"))
        if card is None or card["project_id"] != pid or card["status"] != "todo":
            raise ValueError("not_editable")
        card["attachments"] = [a for a in card.get("attachments") or [] if a["id"] != p.get("attachment_id")]
        return {"card": self.shown(card)}

    def delete(self, p):
        """Only To Do goes; a shelved chat goes back to being a regular chat."""
        pid = self.project(p)
        card = self.cards.get(p.get("id"))
        if card is None or card["project_id"] != pid:
            return {"deleted": False}
        if card["status"] != "todo":
            raise ValueError("invalid_params")
        row = self.fixture.sessions.get(card.get("session_id") or "")
        if row is not None:
            row.pop("board_shelved", None)
        del self.cards[card["id"]]
        self.order.remove(card["id"])
        return {"deleted": True}

    def act(self, p):
        pid = self.project(p)
        card = self.cards.get(p.get("id"))
        if card is None or card["project_id"] != pid or card["revision"] != p.get("revision"):
            raise ValueError("stale_revision")
        action, status = p.get("action"), card["status"]
        sid = card.get("session_id")
        row = self.fixture.sessions.get(sid) if sid else None
        if action == "triage" and status == "todo":
            if row is not None:
                row.pop("board_shelved", None)
            card.pop("hold", None)
            card.pop("waits", None)
            # The gateway stages a To Do card's files into its chat, then forgets them.
            card["started_with"] = [a["name"] for a in card.pop("attachments", None) or []]
            return {"card": self.shown(self.bump(card, status="triage", detail=None))}
        if action == "shelve" and status != "todo":
            if row is not None:
                row["prompts"].clear()
                if row["running"]:
                    self.fixture.complete(sid, "", "interrupted")
                row["board_shelved"] = True
            return {"card": self.shown(self.bump(card, status="todo", detail=None))}
        if action == "retry" and status == "needs_you":
            if row is not None:
                row["prompts"].clear()
            card.pop("waits", None)
            return {"card": self.shown(self.bump(card, status="triage", detail=None))}
        if action == "complete" and status == "needs_you":
            if row is not None and row["running"]:
                raise ValueError("session_busy")
            card.pop("waits", None)
            return {"card": self.shown(self.bump(card, status="done"))}
        if action == "dismiss" and status == "done" and not card.get("dismissed_at"):
            return {"card": self.shown(self.bump(card, dismissed_at=int(time.time())))}
        if action == "reopen" and status == "done":
            return {"card": self.shown(self.bump(card, status="triage", pr=None, detail=None))}
        if action == "merge" and status == "pr_open":
            pr = card.get("pr") or {}
            if (p.get("expected_head_sha"), p.get("expected_base")) != (pr.get("head_sha"), pr.get("base")):
                raise ValueError("pull_request_changed")
            if not pr.get("mergeable"):
                raise ValueError("not_mergeable")
            return {"card": self.shown(self.bump(card, status="done", pr=dict(pr, detail="Merged"),
                                                 detail=f"Merged #{pr['number']}"))}
        raise ValueError("invalid_transition")

    def current_settings(self, pid):
        if pid is None:
            return {"open_prs": self.open_prs, "repo": "", "base_branch": "", "pr_mode": "inherit", "quick_check": ""}
        return {"open_prs": self.open_prs, **self.project_settings(pid)}

    def read_settings(self, p):
        pid = self.project(p) if "project_id" in p else None
        return self.current_settings(pid)

    def configure(self, p):
        pid = self.project(p) if "project_id" in p else None
        if pid is None:
            if set(p) - {"open_prs"} or type(p.get("open_prs")) is not bool:
                raise ValueError("invalid_params")
            self.open_prs = p["open_prs"]
            return self.current_settings(None)
        settings = self.project_settings(pid)
        repo = p.get("repo")
        if repo is not None and repo and (repo.count("/") != 1 or " " in repo):
            raise ValueError("invalid_params")
        mode = p.get("pr_mode")
        if mode is not None and mode not in BOARD_PR_MODES:
            raise ValueError("invalid_params")
        check = p.get("quick_check")
        # One line, as the gateway requires; like the gateway, the fixture only stores it.
        if check is not None and (len(check) > 200 or check != check.strip()
                                  or any(not ch.isprintable() for ch in check)):
            raise ValueError("invalid_params")
        for key in ("repo", "base_branch", "pr_mode", "quick_check"):
            if p.get(key) is not None:
                settings[key] = p[key]
        if "open_prs" in p:
            self.open_prs = bool(p["open_prs"])
        return self.current_settings(pid)
