"""Synthetic Project Manager (`project-manager-v1`) for the native project view journey.

All content is synthetic. The capability is advertised only under
PARITY_PROJECT_MANAGER_ONLY=1, so every other journey keeps today's board. It speaks the
wire contract: `projects.manager.resolve` (one durable session per project), session rows
marked `project_manager`, thread notes as assistant rows whose `display_metadata.home_task`
carries `question` and `card`, `message.reaction`, and `session.updated {threads_changed}`.

Flag files beside the private quota log steer it: `pm-board-change` (a running thread takes a
step and the Project Manager hears `threads_changed`) and `pm-resolve-fail` (refuse the next
resolve). A message to the Project Manager that starts with "Thanks" is answered with a
reaction alone: the emoji arrives live after the receipt and the turn ends without a reply.
"""
import os
import time

PM_REACTION = "👍"
PM_STEP = "edit file · src/cache/policy.rs"


class ProjectManagerLane:
    def __init__(self, fixture):
        self.fixture = fixture
        # Oracle's journey opens projects from its overview into this same project view.
        self.oracle = os.environ.get("PARITY_ORACLE_OVERVIEW_ONLY") == "1"
        self.on = os.environ.get("PARITY_PROJECT_MANAGER_ONLY") == "1" or self.oracle
        # (session, row id, reacted at): a reaction posted, its turn not ended yet.
        self.reacting = None
        self.react_next = None

    def capabilities(self):
        return ["project-manager-v1"] if self.on else []

    def flag(self, name):
        log = self.fixture.quota_log_path
        path = log.with_name(name) if log else None
        if path is None or not path.exists():
            return False
        path.unlink()
        return True

    # --- the conversation ------------------------------------------------------------
    def request(self, method, p):
        if method != "projects.manager.resolve" or not self.on:
            return None
        pid = p.get("project_id")
        # The gateway's params: the project, and the optional profile every canonical call takes.
        if not {"project_id"} <= set(p) <= {"project_id", "profile"} or pid not in self.fixture.projects:
            raise ValueError("not_found")
        if self.flag("pm-resolve-fail"):
            raise ValueError("Synthetic resolve failed")
        sid = f"pm-{pid}"
        created = sid not in self.fixture.sessions
        if created:
            self.seed(pid, sid)
        return {"session_id": sid, "created": created}

    def row(self, role, text, kind=None, **meta):
        row_id = self.fixture.next_row_id
        self.fixture.next_row_id += 1
        message = {"role": role, "text": text, "row_id": row_id}
        if kind:
            message["display_kind"] = kind
        if meta:
            message["display_metadata"] = meta
        return message

    def card_id(self, title):
        board = self.fixture.board
        return next((cid for cid in board.order if board.cards[cid]["title"] == title), None)

    def note(self, title, session, phase, **extra):
        """A thread note as the gateway's supervisor writes it: its text is the one line the
        Project Manager's model replays (`note_line`), its metadata Home's task shape."""
        task = {"session": session, "title": title, "phase": phase, **extra}
        if (card := self.card_id(title)) is not None:
            task["card"] = card
        context = " ".join((extra.get("question") or extra.get("recap") or "").split())
        return self.row("assistant", f"{title} ({phase})" + (f" - {context}" if context else ""), home_task=task)

    def seed(self, pid, sid):
        messages = []
        if pid == "p_gimme":
            messages = [
                self.row("user", "Get the release out this week. Fix the login timeout, tune the cache "
                                 "and pick the icon set."),
                self.row("assistant", "On it. That is three pieces of work, so I started a thread for each and "
                                      "put them on the board. I will post here when one finishes or needs you."),
                self.note("Fix the login timeout", "board-login", "started"),
                self.note("Tune the cache", "board-cache", "started"),
                self.note("Set up CI", "board-ci", "finished", outcome="completed",
                          recap="CI runs on every push now"),
                self.note("Choose the icon set", "board-icons", "blocked", recap="Both icon sets are ready",
                          question="Which icon set should ship with the release: Outline or Filled? "
                                   "Both are ready and MIT licensed."),
            ]
            if self.oracle:
                # Oracle asked on the person's behalf: the gateway records it as Oracle's handoff.
                messages += [
                    self.row("user", "From Oracle, on the user's behalf:\n\nKeep the release to Friday. "
                                     "Anything that slips moves to the next one.", kind="oracle_handoff"),
                    self.row("assistant", "Understood. Friday holds; I will move anything that slips."),
                ]
        self.fixture.sessions[sid] = {
            "title": "Project Manager", "messages": messages, "running": False, "seq": 0,
            "generation": 0, "prompts": [], "model": "mock-model", "project_id": pid,
            "project_manager": pid,
        }

    def submit(self, sid, text):
        """A thanks is acknowledged with a reaction alone (no reply bubble)."""
        row = self.fixture.sessions.get(sid) or {}
        if not self.on or not row.get("project_manager") or not text.strip().casefold().startswith("thanks"):
            return False
        self.react_next = (sid, row["messages"][-1]["row_id"])
        return True

    def release(self):
        """After the receipt: the reaction, live, on the person's message."""
        if self.react_next is None:
            return
        sid, row_id = self.react_next
        self.react_next = None
        reactions = [{"emoji": PM_REACTION, "author": "agent", "at": time.time()}]
        message = next(m for m in self.fixture.sessions[sid]["messages"] if m.get("row_id") == row_id)
        message.setdefault("display_metadata", {})["reactions"] = reactions
        self.fixture.event(sid, "message.reaction", {"row_id": row_id, "reactions": reactions, "role": "user"})
        self.reacting = (sid, time.monotonic())

    def tick(self):
        if not self.on:
            return
        # The turn ends a moment after its reaction, with no text of its own.
        if self.reacting and time.monotonic() - self.reacting[1] > 0.8:
            sid, _ = self.reacting
            self.reacting = None
            self.fixture.complete(sid, "")
        if self.flag("pm-board-change"):
            board = self.fixture.board
            cid = self.card_id("Tune the cache")
            if cid is not None:
                board.bump(board.cards[cid], activity=PM_STEP)
                board.save()
            for sid, row in self.fixture.sessions.items():
                if row.get("project_manager") == "p_gimme":
                    self.fixture.event(sid, "session.updated", {"threads_changed": True})
