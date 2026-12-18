"""Synthetic Oracle overview (`home-overview-v1`) for the native Oracle journey.

All content is synthetic. The capability is advertised only under PARITY_ORACLE_OVERVIEW_ONLY=1,
so every other journey keeps today's Oracle. It speaks the wire contract: `home.overview` (no
params) answers from the seeded project boards and Oracle's own loose threads; Oracle's
conversation carries a project note (`display_metadata.home_project`); and
`session.updated {overview_changed}` is published on Oracle's conversation when the answer
changes.

Flag files beside the private quota log steer it: `oracle-overview-change` (a loose thread takes
a step and Oracle hears `overview_changed`), `oracle-overview-empty` (the overview has nothing:
no projects, no threads) and `oracle-overview-fail` (refuse the next read).
"""
import os

ORACLE_HOME = "fixture-shared-home"
ORACLE_STEP = "web search · community highlights"
ORACLE_NEXT_STEP = "edit file · newsletter/march.md"
ORACLE_LOOSE = [
    {"session": "oracle-newsletter", "title": "Draft the March newsletter", "phase": "started",
     "activity": ORACLE_STEP},
    {"session": "oracle-venue", "title": "Book the offsite venue", "phase": "blocked",
     "detail": "Two venues hold Friday. Should I book the harbour hall or the garden room?"},
]
ORACLE_NOTE_LINE = "Choose the icon set: Outline or Filled? Both are ready and MIT licensed."


class OracleOverviewLane:
    def __init__(self, fixture):
        self.fixture = fixture
        self.on = os.environ.get("PARITY_ORACLE_OVERVIEW_ONLY") == "1"
        self.threads = [dict(thread) for thread in ORACLE_LOOSE]
        if self.on:
            self.seed()

    def capabilities(self):
        return ["home-overview-v1"] if self.on else []

    def flag(self, name, consume=True):
        log = self.fixture.quota_log_path
        path = log.with_name(name) if log else None
        if path is None or not path.exists():
            return False
        if consume:
            path.unlink()
        return True

    def row(self, role, text, kind=None, **meta):
        row_id = self.fixture.next_row_id
        self.fixture.next_row_id += 1
        message = {"role": role, "text": text, "row_id": row_id}
        if kind:
            message["display_kind"] = kind
        if meta:
            message["display_metadata"] = meta
        return message

    def seed(self):
        """Oracle's conversation, and the sessions of its own threads."""
        newsletter, venue = self.threads
        self.fixture.sessions[ORACLE_HOME] = {
            "title": "Home", "running": False, "seq": 0, "generation": 0, "prompts": [],
            "messages": [
                self.row("user", "What needs me today? Also start on the March newsletter, and find us "
                                 "a venue for the offsite."),
                self.row("assistant", "I started both. The newsletter is under way; the venue search has a "
                                      "question for you. Gimme's Project Manager has one too."),
                self.row("assistant", f"{newsletter['title']}: task started.",
                         home_task={"session": newsletter["session"], "title": newsletter["title"],
                                    "phase": "started"}),
                self.row("assistant", f"Gimme: {ORACLE_NOTE_LINE}",
                         home_project={"project": "p_gimme", "name": "Gimme", "manager_session": "pm-p_gimme",
                                       "kind": "needs_you", "line": ORACLE_NOTE_LINE}),
            ],
        }
        for thread, messages in (
            (newsletter, [{"role": "user", "content": "Draft the March newsletter"},
                          {"role": "assistant", "content": "Collecting the community highlights first."}]),
            (venue, [{"role": "user", "content": "Find a venue for the offsite"},
                     {"role": "assistant", "content": venue["detail"]}]),
        ):
            self.fixture.sessions[thread["session"]] = {
                "title": thread["title"], "messages": messages, "running": thread["phase"] == "started",
                "seq": 0, "generation": 1 if thread["phase"] == "started" else 0, "prompts": [],
                "model": "mock-model",
            }

    # --- home.overview -------------------------------------------------------------------
    def project(self, pid, project):
        board = self.fixture.board
        cards = [board.shown(board.cards[cid]) for cid in board.order
                 if board.cards[cid]["project_id"] == pid and not board.cards[cid].get("dismissed_at")]

        def count(*statuses):
            return sum(1 for card in cards if card["status"] in statuses)

        waiting = [card for card in cards if card["status"] == "needs_you"]
        manager = f"pm-{pid}"
        return {
            "id": pid, "name": project["name"],
            "manager_session": manager if manager in self.fixture.sessions else None,
            "counts": {"needs_you": count("needs_you"), "running": count("running", "triage"),
                       "pr_open": count("pr_open"), "todo": count("todo")},
            "needs": [{"card": card["id"], "session": card["session_id"], "title": card["title"],
                       "detail": (card.get("detail") or "")[:160]} for card in waiting[:3]],
        }

    def overview(self):
        if self.flag("oracle-overview-empty", consume=False):
            return {"projects": [], "threads": []}
        projects = [self.project(pid, project) for pid, project in self.fixture.projects.items()
                    if not project.get("archived")]
        # What needs the person first, then what is running, then by recent activity.
        projects.sort(key=lambda p: (0 if p["counts"]["needs_you"] else 1 if p["counts"]["running"] else 2))
        return {"projects": projects[:50], "threads": [dict(thread) for thread in self.threads]}

    def request(self, method, p):
        if method != "home.overview" or not self.on:
            return None
        if p:
            raise ValueError("invalid_params")
        if self.flag("oracle-overview-fail"):
            raise ValueError("Synthetic overview read failed")
        return self.overview()

    def tick(self):
        if not self.on:
            return
        if self.flag("oracle-overview-change"):
            self.threads[0]["activity"] = ORACLE_NEXT_STEP
            if ORACLE_HOME in self.fixture.sessions:
                self.fixture.event(ORACLE_HOME, "session.updated", {"overview_changed": True})
