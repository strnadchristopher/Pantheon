"""Synthetic producers for the revive-ui features (`PARITY_REVIVE_ONLY=1`). All content is synthetic.

- `session.suggest_next`: one short guess per settled reply, echoing `after`. Flag files beside the
  private quota log: `suggest-unknown` answers as an owner without the method; `suggest-none` answers
  with no guess.
- `complete.slash` / `command.dispatch`: two built-in commands (`/status` prints, `/explain` prefills),
  one that refuses (`/broken`) and a skill (`/release-notes`).
- `display.*`: a Bot Screen that starts stopped and issues tickets for a private synthetic RFB
  WebSocket. `screen-missing` reports the screen as uninstalled.

Every request it answers is appended to `revive-calls.jsonl` beside the quota log.
"""
import hashlib
import json
import os
import time
from typing import Any

if "SyntheticScreen" not in globals():
    from revive_screen_fixture import SyntheticScreen

SLASH_ITEMS = [
    {"text": "/status", "meta": "Show this chat's status", "kind": "command"},
    {"text": "/explain", "meta": "Explain the last reply", "kind": "command"},
    {"text": "/broken", "meta": "Always refuses (synthetic)", "kind": "command"},
    {"text": "/release-notes", "meta": "⚡ Draft release notes", "kind": "skill"},
    # A registry command the desktop doesn't run: `commands.catalog` gates it out of the list.
    {"text": "/stash-terminal", "meta": "Terminal only (synthetic)", "kind": "command"},
]
CATALOG = {
    "commands": {"/status": {"desktop": None}, "/explain": {"desktop": None}, "/broken": {"desktop": None},
                 "/stash-terminal": {"desktop": "terminal"}},
    "canon": {"/status": "/status", "/explain": "/explain", "/broken": "/broken", "/stash-terminal": "/stash-terminal"},
    "retired": {},
}


class ReviveLane:
    def __init__(self, fixture, log_path):
        self.fixture = fixture
        # The board journey checks the same session controls inside a board chat.
        self.on = os.environ.get("PARITY_REVIVE_ONLY") == "1" or os.environ.get("PARITY_PROJECT_BOARD_ONLY") == "1"
        self.flags = log_path.parent if log_path else None
        self.calls = log_path.with_name("revive-calls.jsonl") if log_path else None
        self.lease: dict[str, Any] = {"holder": "agent", "viewer_hash": None, "since": time.time(), "epoch": 1,
                                      "reason": ""}
        self.running = False
        self.holder = None
        self.shown = "browser"
        self.screen = SyntheticScreen(self) if os.environ.get("PARITY_REVIVE_ONLY") == "1" else None
        self.viewers: set[str] = set()

    def flag(self, name, keep=False):
        path = self.flags / name if self.flags else None
        if path is not None and path.exists():
            if not keep:
                path.unlink()
            return True
        return False

    def log(self, method, params):
        if self.calls is not None:
            with self.calls.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps({"method": method, "params": params}) + "\n")

    def request(self, method, p):
        if not self.on:
            return None
        handler = {
            "session.suggest_next": self.suggest,
            "complete.slash": self.slash,
            "commands.catalog": lambda _method, _p: CATALOG,
            "command.dispatch": self.dispatch,
            # The composer's meter reads the same breakdown as the evidence lane's chip.
            "session.context_breakdown": lambda _method, p: self.fixture.five.context(p.get("session_id")),
        }.get(method)
        if handler is None and method.startswith("display."):
            handler = self.display
        if handler is None:
            return None
        self.log(method, p)
        return handler(method, p)

    # ── next prompt ───────────────────────────────────────────────────────────────────────────

    def suggest(self, method, p):
        if self.flag("suggest-unknown", keep=True):
            # The owner's own verdict for a method it does not serve (gateway/session_controls.py).
            class UnknownMethod(ValueError):
                rpc_error: dict[str, object]

            error = UnknownMethod("unknown_method")
            error.rpc_error = {"code": -32601,
                               "message": f"unknown method: {method} — not available on this Hermes backend",
                               "data": {"reason": "unknown_method"}}
            raise error
        sid, after = p.get("session_id"), p.get("after")
        if not isinstance(after, str) or sid not in self.fixture.sessions:
            raise ValueError("invalid_params")
        guess = None if self.flag("suggest-none") else "Ship the synthetic notes"
        return {"session_id": sid, "after": after, "suggestion": guess}

    # ── slash commands ────────────────────────────────────────────────────────────────────────

    def slash(self, method, p):
        text = (p.get("text") or "").lstrip("/").lower()
        return {"items": [item for item in SLASH_ITEMS if item["text"][1:].startswith(text)]}

    def dispatch(self, method, p):
        name = p.get("name")
        if name == "status":
            return {"type": "exec", "output": "Synthetic status: 3 turns, mock-model"}
        if name == "restart":
            if p.get("session_id") not in self.fixture.sessions or p.get("arg") not in (None, "", "--force"):
                raise ValueError("invalid_params")
            if p.get("arg") == "--force":
                return {"type": "exec", "output": "Force restarting: 1 running chat interrupted; it continues after the restart."}
            return {"type": "exec", "output": "Restart requested"}
        if name == "explain":
            return {"type": "prefill", "message": "Explain the last reply in two sentences"}
        if name == "broken":
            raise ValueError("command_failed")
        if name == "release-notes":
            return {"type": "skill", "message": "Draft synthetic release notes.", "display": "/release-notes"}
        return None

    # ── bot screen ────────────────────────────────────────────────────────────────────────────

    def status(self):
        installed = not self.flag("screen-missing", keep=True)
        return {"profile": "synthetic", "supported": True, "installed": installed,
                "missing": [] if installed else ["xvnc", "xfce4"], "running": self.running and installed,
                "geometry": "1920x1080", "install_command": None if installed else "sudo apt install tigervnc",
                "blocker": None, "lease": dict(self.lease), "profile_key": "synthetic",
                "screens": [{"id": name, "display": display, "missing": None} for name, display in
                            (("browser", ":99"), ("desktop", ":20"))] if self.running and installed else []}

    def display(self, method, p):
        verb = method.split(".", 1)[1]
        if verb == "status":
            return self.status()
        if verb == "start":
            self.running = True
            return self.status()
        if self.screen is None:
            raise ValueError("screen_fixture_unavailable")
        with self.screen.lock:
            return self.viewer_request(verb, p)

    def viewer_request(self, verb, p):
        viewer = p.get("viewer_id")
        if verb == "observe":
            if not self.running:
                raise ValueError("screen_stopped")
            if viewer not in self.viewers:
                viewer = f"viewer-{len(self.viewers) + 1}"
                self.viewers.add(viewer)
            ticket = self.screen.ticket(viewer)
            self.shown = p.get("screen") or "browser"
            return {**self.status(), "screen": self.shown, "ticket": ticket, "path": "/api/display/ws", "viewer_id": viewer}
        if verb == "lease.acquire" and viewer in self.viewers:
            if self.holder != viewer:
                self.holder = viewer
                self.set_lease("human", hashlib.sha256(viewer.encode()).hexdigest()[:12], p.get("reason") or "")
            return {"lease": dict(self.lease)}
        if verb == "lease.release" and viewer in self.viewers:
            self.release_viewer(viewer, p.get("epoch"))
            return {"lease": dict(self.lease)}
        raise ValueError("viewer_mismatch")

    def release_viewer(self, viewer, epoch=None):
        if self.holder == viewer and (epoch is None or self.lease["epoch"] == epoch):
            self.holder = None
            self.set_lease("agent", None, "")

    def set_lease(self, holder, viewer_hash, reason):
        self.lease = {"holder": holder, "viewer_hash": viewer_hash, "since": time.time(),
                      "epoch": self.lease["epoch"] + 1, "reason": reason, "screen": self.shown}
        self.fixture.screen_lease_event(dict(self.lease))
