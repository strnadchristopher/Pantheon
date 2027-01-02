"""Staged chats for the sidebar lane (`PARITY_SIDEBAR_GROUPS_ONLY=1`): invented names, safe to publish."""
import base64
import json
import os
import time
from pathlib import Path

# Newest first: title, project, agent, latest line.
SIDEBAR_CHATS = (
    ("Offline maps for the coast walk", "p_trail", "Juniper", "Tiles for the north shore are saved."),
    ("Autumn seed order", "p_garden", "Moss", "Three packets are back in stock."),
    ("A title long enough that it has to be cut before it reaches the row's edge", "p_trail", "Wren", "Drafted."),
    ("Repaint the potting shed", None, "Moss", "Two coats of sage should do it."),
    ("Summit photo captions", "p_long", "Bartholomew", "Twelve captions are ready to read."),
    ("What makes bread rise?", None, None, "Yeast eats sugar and breathes out gas."),
)
# Under those, so no row on a published screenshot reads "Synthetic chat".
SIDEBAR_MORE = ("Packing list for the hut", "Compost ratios", "Tide table for Sunday", "Trail marker icons", "Seed tray labels")


class SidebarGroupsLane:
    def __init__(self, fixture):
        self.fixture = fixture
        folder = Path(fixture.quota_log_path).parent if fixture.quota_log_path else None
        # The real gateway keeps this document on disk; so does the lane, for its restart check.
        self.settings = folder / "sidebar-ui-settings.json" if folder else None
        if self.settings and self.settings.exists():
            fixture.shell_ui_settings = json.loads(self.settings.read_text(encoding="utf-8"))
        fixture.r5_project("Trail Guide", "#4f9dff", pid="p_trail")
        fixture.r5_project("Garden", "#34c38f", pid="p_garden")
        fixture.r5_project("The Long Winter Expedition Journal", "#a78bfa", pid="p_long")
        if "quadrant_png" not in globals():  # the bundled fixture is one file and defines it
            from media_fixture import quadrant_png
        else:
            quadrant_png = globals()["quadrant_png"]
        # A logo stored before this window opened, which the client has to read.
        logo = base64.b64encode(quadrant_png(64, 64)).decode()
        fixture.projects["p_long"].update(icon="logo:staged", logo=logo)
        self.staged = {}
        listed = [sid for sid, row in reversed(fixture.sessions.items())
                  if sid.startswith("synthetic-") and row["messages"]]
        for sid, (title, project, agent, latest) in zip(listed, SIDEBAR_CHATS):
            fixture.sessions[sid].update(title=title, project_id=project)
            self.staged[sid] = {"agent_name": agent, "latest": latest}
        for index, sid in enumerate(listed[len(SIDEBAR_CHATS):]):
            fixture.sessions[sid].update(title=SIDEBAR_MORE[index % len(SIDEBAR_MORE)], project_id=None)
            self.staged[sid] = {"latest": "Ready when you are."}

        # Two staged chats are at work, so In Progress has rows to fold.
        for sid in listed[:2]:
            self.staged[sid]["running"] = True
        self.hidden = set(fixture.sessions) - set(self.staged)

    def decorate(self, rows):
        """Only staged chats, and any started since."""
        rows[:] = [{**row, **self.staged.get(row["session_id"], {})}
                   for row in rows if row["session_id"] not in self.hidden]

    def save(self):
        if self.settings:
            self.settings.write_text(json.dumps(self.fixture.shell_ui_settings), encoding="utf-8")


def sidebar_groups_enabled():
    return os.environ.get("PARITY_SIDEBAR_GROUPS_ONLY") == "1" or sidebar_goals_enabled()


def sidebar_goals_enabled():
    return os.environ.get("PARITY_SIDEBAR_GOALS_ONLY") == "1"


# The asks lane (`PARITY_SIDEBAR_GOALS_ONLY=1`): id, title, project, agent, state, goal, line, its kind,
# seconds in that state, and the tool command a chat's newest line shows.
GOAL_ROWS = (
    ("goal-tiles", "Offline map tiles", "p_trail", "Juniper", "running", "Coast walk release",
     "Running scripts/tiles --region north", "action", 5400, "terminal: scripts/tiles --region north --zoom 14"),
    ("goal-photos", "Summit photos", "p_trail", "Wren", "running", "Coast walk release",
     "Waiting on background work", "status", 3000, "terminal: python3 resize.py photos/*.jpg"),
    ("goal-store", "Store listing", "p_trail", "Finch", "needs_you", "Coast walk release",
     "Which cover photo should lead, the cliffs or the lighthouse?", "ask", 600, "read_file: store/listing.md"),
    ("goal-seeds", "Seed order", "p_garden", "Moss", "running", "Spring planting",
     "Thinking", "thinking", 4200, "web_search: heirloom tomato seed stock"),
    ("goal-beds", "Raised bed plan", "p_garden", "Fern", "running", "Spring planting",
     "Editing beds.svg", "action", 1200, "patch: plans/beds.svg"),
    ("goal-bread", "Bread timing", None, None, "running", None,
     "No progress for a while", "stalled", 2400, "execute_code: proof_time(18.5)"),
    ("goal-hut", "Hut packing list", "p_trail", "Lark", "done", "Coast walk release",
     "The list is ready: 31 items, 9.4 kg.", "summary", 900, "write_file: hut/packing.md"),
    ("goal-form", "Guest book form", "p_trail", "Finch", "done", "Guest book",
     "The form is on the hut page.", "summary", 1500, "patch: hut/guestbook.html"),
    ("goal-notes", "Older notes list", "p_trail", "Lark", "done", "Guest book",
     "Older notes show under the form.", "summary", 2100, "patch: hut/notes.html"),
    ("goal-compost", "Compost ratios", "p_garden", "Moss", "done", None,
     "Three parts brown to one part green.", "summary", 7200, "read_file: compost.md"),
)


# What the person asked for, and what came of it, by the ask's goal or its one thread.
ASKS = {
    "Coast walk release": {"asked": "Get the coast walk ready to publish: maps, photos and the store page."},
    "Spring planting": {"asked": "Plan the spring planting, seeds and beds."},
    "Guest book": {
        "asked": "I want visitors to be able to leave a note on the hut page, and read the older ones.",
        "kind": "new", "summary": "Visitors can leave a note on the hut page, and older notes show under it.",
        "how": "Open the hut page and write in the box under the photo. Notes show at once.",
        "delivered": [{"kind": "pr", "target": "https://example.invalid/trail/pull/12", "label": "PR #12",
                       "session_id": "goal-form"},
                      {"kind": "artifact", "target": "/synthetic/trail/guest-book.png", "label": "Guest book preview",
                       "session_id": "goal-form"}]},
    "goal-compost": {"asked": "What ratio should the compost be?", "kind": "answer"},
}
PLANNING = {"id": "ask:plan", "title": "Hut booking calendar", "project_id": "p_trail", "project_name": "Trail Guide",
            "state": "running", "line": "Juniper is working out the plan", "line_kind": "status", "lead": None,
            "session_id": "goal-manager", "asked": "Let people book the hut.", "asked_at": None, "parts": [],
            "kind": None, "how": "", "delivered": []}


def seed_goals(attention):
    """The staged rows in both the attention feed and the chat list. The list has them in another order, as if
    the last ones had just been busy."""
    lane = attention.fixture.sidebar_groups
    lane.hidden |= set(attention.fixture.sessions)
    lane.staged.clear()
    now = time.time()
    attention.work = {"asks": ASKS, "seen": {"goal-hut"}, "planning": [{**PLANNING, "since": now - 200}]}
    for index, (sid, title, project, agent, state, goal, line, kind, ago, latest) in enumerate(GOAL_ROWS):
        attention.add({"key": sid, "session_id": sid, "title": title, "kind": "task", "state": state,
                       "project_id": project, "line": line, "line_kind": kind, "since": now - ago, "ask": None,
                       "review": None, "card": None, "agent_name": agent, "goal": goal})
        attention.fixture.sessions[sid].update(project_id=project, unread=sid == "goal-hut", pinned=False)
        lane.staged[sid] = {"agent_name": agent, "latest": latest, "last_active_at": now - 60 * (9 - index)}


def reload_list(attention):
    """`active_chats.changed`, which has the client read its chat list again."""
    attention.write({"jsonrpc": "2.0", "method": "event", "params": {
        "type": "active_chats.changed", "session_id": "",
        "payload": {"revision": 1, "sessions": [], "closed": [], "profile_id": "synthetic-profile"}}})


def tick_goals(attention):
    """What the journey asks for: an agent at work, or a thread that finished."""
    if attention.flag("goals-activity"):
        attention.rows["goal-beds"]["line"] = "Running tests"
        attention.fixture.sidebar_groups.staged["goal-beds"]["last_active_at"] = time.time()
        attention.changed()
        reload_list(attention)
    if attention.flag("goals-finish"):
        attention.rows["goal-tiles"].update(state="done", line="Tiles are saved.", line_kind="summary", since=time.time())
        attention.fixture.sessions["goal-tiles"]["running"] = False
        attention.changed()
        reload_list(attention)
