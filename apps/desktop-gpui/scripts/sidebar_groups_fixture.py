"""Staged chats for the sidebar lane (`PARITY_SIDEBAR_GROUPS_ONLY=1`): invented names, safe to publish."""
import base64
import json
import os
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
    return os.environ.get("PARITY_SIDEBAR_GROUPS_ONLY") == "1"
