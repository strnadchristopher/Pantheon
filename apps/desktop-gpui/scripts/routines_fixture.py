"""Routines as the dashboard and the gateway serve them (`PARITY_ROUTINES_ONLY=1`, `PARITY_PAGES_ONLY=1`).

The snapshot is ``routines.json`` beside the quota log (only the routines journey supplies it), with the
routines this window created on top. ``routines.snapshot`` / ``routines.action`` answer it as
gateway/routine_attention.py does, and ``routine-needs-event.json`` (written by the journey) is pushed
once as a ``routines.needs_you`` event, as the gateway's watcher pushes a routine that newly needs you.
"""
import json
import os
import time
from pathlib import Path


def routines_enabled():
    return "1" in (os.environ.get("PARITY_ROUTINES_ONLY"), os.environ.get("PARITY_PAGES_ONLY"))


def _routine_edit(row, action):
    if not action["value"].startswith("every "):
        raise ValueError("invalid_params")
    row.update(schedule=action["value"], schedule_text=action["value"])


def _routine_care(row, action):
    row["care"]["enabled"] = action["value"] == "on"


def _routine_repair(row, action):
    if action["value"] == "now":
        row["repair"].update(status="investigating", headline="Pantheon is looking into it")
        row["needs_you"] = None
    else:
        row["repair"]["enabled"] = action["value"] == "on"


def _routine_ask(row, action):
    need = row.get("needs_you") or {}
    if need.get("key") != action["value"]:
        raise ValueError("invalid_params")
    row["needs_you"] = None


# verb -> (row, action) -> None, as the dashboard's routine actions (hermes_cli/web_server_routines.py).
ROUTINE_ACTIONS = {
    "pause": lambda row, action: row.update(state="paused"),
    "resume": lambda row, action: row.update(state="active"),
    "run": lambda row, action: row.update(state="running"),
    "edit": _routine_edit,
    "notify": lambda row, action: row.update(notify=action["value"]),
    "lifetime": lambda row, action: row.update(lifetime=action["value"]),
    "care": _routine_care,
    "keep": lambda row, action: row.update(review=None, review_at="2026-02-04T08:00:00+00:00"),
    "budget": lambda row, action: row["care"].update(budget=int(action["value"])),
    "undo": lambda row, action: row["care"].update(can_undo=False),
    "repair": _routine_repair,
    "ask": _routine_ask,
}


def fleet_sample(paused, waiting):
    """``compute.fleet`` as the gateway answers it: one computer open, one in use, one down, one never heard from."""
    now = time.time()

    def host(name, state, why, load=None, agents=(0, 4), **more):
        said = {"name": name, "label": name.title(), "state": state, "why": why, "load": load, "hours": "always",
                "reported_at": now - 5 if load else None, "agents": {"running": agents[0], "limit": agents[1]},
                "open_until": None, "opens_at": None, "override": None, "paused": None, "hold": None, "work": [], **more}
        if name in paused:
            said.update(state="paused", why="Paused by the user", paused={"who": "the user", "at": now})
        return said

    chart = {"id": "chart", "kind": "lane", "title": "Build the tide chart app", "owner": "synthetic-096",
             "state": "running", "started": now - 1500}
    guide = {"id": "guide", "kind": "agent", "title": "Write the harbour guide", "owner": None,
             "state": "paused", "started": now - 4200}
    film = {"id": "film", "kind": "agent", "title": "Render the lighthouse film", "owner": "synthetic-096",
            "why": "every computer is taken", "since": now - 600,
            "hosts": {"archie": "it has 1 of 1 agents", "sonnet": "The user is on this computer",
                      "haiku": "the computer is off, asleep or unreachable", "noah": "it has no GPU for this"}}
    return {"at": now, "waiting": [film] if waiting else [], "hosts": [
        host("archie", "open", "Open to agents until 4:00 PM", agents=(1, 4), work=[chart], hours="Sun-Fri 02:00-16:00",
             load={"cpu": .35, "ram": .4, "disk_free_gb": 310, "gpu_busy": False}, open_until=now + 7200),
        host("sonnet", "in_use", "The user is on this computer", agents=(1, 2), work=[guide],
             load={"cpu": .2, "ram": .55, "disk_free_gb": 120, "gpu_busy": None}),
        host("haiku", "down", "the computer is off, asleep or unreachable", agents=(0, 2), reported_at=now - 5400,
             load={"cpu": .1, "ram": .3, "disk_free_gb": 64, "gpu_busy": None}),
        host("noah", "open", "Always open to agents", agents=(0, 2)),
    ]}


class RoutinesLane:
    def __init__(self, fixture):
        self.fixture = fixture
        self.paused = set()

    def file(self):
        path = self.fixture.quota_log_path
        return path.with_name("routines.json") if path else None

    def snapshot(self, action=None):
        # Only the explicit routines journey supplies this synthetic profile.
        file = self.file()
        snapshot = (json.loads(file.read_text(encoding="utf-8-sig")) if file and file.exists()
                    else {"routines": [], "items": []})
        for row in self.fixture.routines:
            snapshot["routines"].insert(0, {
                "id": row["id"], "name": row.get("name") or "Untitled", "schedule": row["schedule"],
                "source": "cron", "state": "active", "mode": "script" if row.get("no_agent") else "agent",
                "notify": row.get("routine_notify", "changes"), "lifetime": row.get("routine_lifetime", "review"),
                "history": [],
            })
        snapshot["needs_you_count"] = sum(bool(row.get("needs_you")) for row in snapshot["routines"])
        if action is None:
            return snapshot
        if not file or file.with_suffix(".offline").exists():
            raise ValueError("Routine service is unavailable")
        verb, key = action["action"], action["id"]
        if verb == "dismiss":
            snapshot["items"] = [item for item in snapshot["items"] if item["id"] != key]
        else:
            row = next(r for r in snapshot["routines"] if r["id"] == key)
            if verb not in ROUTINE_ACTIONS:
                raise ValueError("Unknown fixture action")
            ROUTINE_ACTIONS[verb](row, action)
        tmp = file.with_suffix(".writing")
        tmp.write_text(json.dumps(snapshot), encoding="utf-8")
        tmp.replace(file)
        return snapshot

    def request(self, method, p):
        """``compute.*``, and ``routines.*`` and ``client.presence`` on the routines journey; None otherwise."""
        if method.startswith("compute."):
            return self.fleet(method, p)
        if not routines_enabled():
            return None
        if method == "routines.snapshot":
            return self.snapshot()
        if method == "routines.action":
            return self.snapshot(p)
        if method == "routines.chat.resolve":
            return self.chat(p["id"])
        if method == "results.days":
            return self.results_days(p)
        if method == "artifacts.list":
            return self.artifacts_list(p)
        if method == "client.presence":
            return {"foreground": p["foreground"]}
        return None

    def fleet(self, method, p):
        """The word in ``fleet.txt`` (the pages journey writes it): ``empty``, ``fail`` or ``refuse``."""
        if os.environ.get("PARITY_PAGES_ONLY") != "1":  # Every other journey has a gateway without a fleet.
            error = ValueError("unknown_method")
            error.rpc_error = {"code": -32601, "message": f"unknown method: {method}", "data": {"reason": "unknown_method"}}
            raise error
        path = self.fixture.quota_log_path
        file = path.with_name("fleet.txt") if path else None
        word = file.read_text(encoding="utf-8") if file and file.exists() else ""
        if word == "fail" or (word == "refuse" and method == "compute.control"):
            raise ValueError("The fleet is unavailable")
        if method == "compute.control":
            (self.paused.add if p["do"] == "pause" else self.paused.discard)(p["host"])
        return fleet_sample(self.paused, word != "empty")

    def chat(self, job):
        """The job's one chat, as gateway/session_job_chat.py binds it."""
        sid = f"job-chat-{job}"
        created = sid not in self.fixture.sessions
        if created:
            self.fixture.sessions[sid] = {
                "title": "Job chat", "messages": [], "running": False, "seq": 0, "generation": 0,
                "prompts": [], "model": "mock-model", "job_chat": True}
        return {"session_id": sid, "created": created}

    def results_days(self, p):
        """The pages in ``results.json`` by cursor (the pages journey supplies it; None otherwise)."""
        path = self.fixture.quota_log_path
        file = path.with_name("results.json") if path else None
        if file is None or not file.exists():
            return None
        try:
            pages = json.loads(file.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            raise ValueError("Results are unavailable") from None
        cursors = [None, *(page["next"] for page in pages)]
        return pages[cursors.index(p.get("before"))]

    def artifacts(self):
        """What ``artifacts.json`` holds (the pages journey writes it), or None."""
        path = self.fixture.quota_log_path
        file = path.with_name("artifacts.json") if path else None
        if file is None or not file.exists():
            return None
        try:
            return json.loads(file.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            raise ValueError("Artifacts are unavailable") from None

    def artifacts_list(self, p):
        """As gateway/artifacts.py answers, nine to a page."""
        found, query = self.artifacts(), (p.get("query") or "").lower()
        if found is None:
            return None
        found = [row for row in found if query in row["title"].lower() or query in row["thread"].lower()]
        counts = {}
        for row in found:
            counts[row["kind"]] = counts.get(row["kind"], 0) + 1
        found = [row for row in found if p.get("kind") in (None, row["kind"])]
        start = next((at + 1 for at, row in enumerate(found) if row["id"] == p.get("before")), 0)
        page = found[start:start + 9]
        return {"artifacts": [{k: v for k, v in row.items() if k != "picture"} for row in page], "counts": counts,
                "next": page[-1]["id"] if start + 9 < len(found) else None, "indexing": False}

    def artifact_file(self, route, p):
        """A stored artifact read through the thread that made it; None for any other file."""
        row = next((row for row in (routines_enabled() and self.artifacts()) or []
                    if row["path"] == p.get("path") and row["session_id"] == p.get("session_id")), None)
        if row is None:
            return None
        if route == "/api/fs/read-data-url":
            return {"dataUrl": row["picture"]}
        text = Path(row["path"]).read_text(encoding="utf-8")
        return {"text": text, "binary": False, "language": "markdown", "byteSize": len(text), "truncated": False,
                "path": row["path"]}

    def push_needs(self, write):
        """Push the journey's ``routine-needs-event.json`` once, as the gateway's watcher does."""
        path = self.fixture.quota_log_path
        need = path.with_name("routine-needs-event.json") if path else None
        if need is None or not need.exists():
            return
        payload = json.loads(need.read_text(encoding="utf-8"))
        need.unlink()
        write({"jsonrpc": "2.0", "method": "event", "params": {"type": "routines.needs_you", "payload": payload}})
