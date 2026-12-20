"""Disposable native journey: return after time away, manage a routine, discuss a change."""
import json
import time
from datetime import UTC, datetime, timedelta
from pathlib import Path

from parity_driver import require
from shell_acceptance import set_appearance


def sample():
    now = datetime.now(UTC)
    at = (now - timedelta(minutes=23)).isoformat()
    result = "The retry fix is ready for review. Tests passed; it hasn’t shipped."
    briefing = "Your afternoon opened up. Want to pick up the desktop redesign?"
    common = {"state": "active", "notify": "changes", "lifetime": "ongoing", "source": "cron",
              "mode": "script", "last_at": at, "history": []}
    return {"routines": [
        {**common, "id": "morning", "name": "Morning briefing", "schedule": "Every weekday morning",
         "why": "Flag calendar conflicts and changes to my day.", "mode": "gated",
         "lifetime": "briefing", "review": "Briefings haven’t been opened lately",
         "schedule_text": "Weekdays at 9:00 AM",
         "needs_you": {"kind": "review", "reason": "Choose whether the morning briefing should keep running."},
         "next_at": (now + timedelta(days=(7 - now.weekday()) or 7)).replace(hour=14, minute=0).isoformat(), "last_result": briefing,
         "care": {"enabled": False, "calls": 4, "tokens": 2781, "budget": 10000, "can_undo": False},
         "history": [{"at": at, "status": "change", "summary": briefing}]},
        {**common, "id": "gimme", "name": "Gimme errors", "schedule": "Webhook", "mode": "event",
         "source": "webhook", "last_result": result,
         "history": [{"at": at, "status": "change", "summary": result, "session_id": "synthetic-096"}]},
        {**common, "id": "backup", "name": "Backup health", "schedule": "Every night at 2:00 AM"},
        {**common, "id": "delivery", "name": "Package delivery", "schedule": "Every hour", "state": "finished"},
    ], "items": [
        {"id": "fix", "routine_id": "gimme", "title": "Gimme", "kind": "change", "at": at,
         "summary": result, "session_id": "synthetic-096"},
        {"id": "today", "routine_id": "morning", "title": "Morning briefing", "kind": "briefing",
         "at": at, "summary": briefing},
    ]}


def journey(window, out, log):
    store = Path(log).with_name("routines.json")
    store.write_text(json.dumps(sample()), encoding="utf-8")

    def snapshot():
        return json.loads(store.read_text(encoding="utf-8"))

    def shot(name):
        window.ids.move(0, 0)
        time.sleep(.35)
        window.png(out / f"routines-{name}.png")
        (out / f"routines-{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")

    try:
        window.resize("wide")
        set_appearance(window)
        window.click("sidebar-routines")
        window.wait(lambda f: "routine-row" in f["anchors"], "No routine inventory")
        require("rightbar-routines" not in window.read()["anchors"], "Routines also appears in the right sidebar")
        shot("home")
        window.click("routine-row")
        window.wait(lambda f: "routine-toggle" in f["anchors"], "Missing pause action")
        shot("detail")
        flag = store.with_suffix(".offline")
        flag.touch()
        window.click("routine-toggle")
        shot("offline")
        require(snapshot()["routines"][0]["state"] == "active", "failed action was applied")
        flag.unlink()
        window.click("routine-retry")
        window.wait(lambda f: "routine-retry" not in f["anchors"], "retry did not recover")
        time.sleep(.35)
        for state in ("paused", "active"):
            window.click("routine-toggle")
            window.wait(lambda f: snapshot()["routines"][0]["state"] == state, f"did not reach {state}")
            shot(state)
        window.click("routine-controls")
        window.click("routine-notify-failures")
        window.wait(lambda f: snapshot()["routines"][0]["notify"] == "failures", "notification preference lost")
        window.click("routine-notify-changes")
        window.wait(lambda f: snapshot()["routines"][0]["notify"] == "changes", "could not restore changes")
        window.click("routine-care")
        window.wait(lambda f: snapshot()["routines"][0]["care"]["enabled"], "care not enabled")
        shot("controls")
        window.click("routine-back")
        window.click("close")
        window.ready()
        set_appearance(window, "Light")
        window.resize("narrow")
        window.click("sidebar-routines")
        shot("compact")
        window.wait(lambda f: "routine-row" in f["anchors"], "Compact routines list clipped its first row")
        window.click("routine-row")
        window.click("routine-run")
        window.wait(lambda f: snapshot()["routines"][0]["state"] == "running", "Run now did not start the routine")
        window.click("routine-edit")
        window.click("routine-edit-field")
        window.ids.key("a", "Control_L")
        window.ids.type_ascii("bad schedule")
        window.click("routine-edit-save")
        window.wait(lambda f: "routine-input-error" in f["anchors"],
                    "a refused schedule did not leave the editor open and explain the error")
        require(snapshot()["routines"][0]["schedule"] != "bad schedule", "invalid schedule reached storage")
        window.click("routine-edit-field")
        window.ids.key("a", "Control_L")
        window.ids.type_ascii("every 3h")
        window.click("routine-edit-save")
        window.wait(lambda f: snapshot()["routines"][0]["schedule"] == "every 3h", "Edit did not save")
        window.click("routine-back")
        window.resize("wide")
        window.click("routine-new")
        window.wait(lambda f: "management-routine-script" in f["anchors"], "creation form missing")
        require("management-instructions" not in window.read()["anchors"], "script-only must be the default")
        for key, value in (("management-name", "Capacity check"), ("management-detail", "every 2h"),
                           ("management-routine-script", "capacity.py")):
            window.click(key)
            window.ids.type_ascii(value)
        shot("new")
        window.click("management-save")
        created = store.with_name("created.json")
        window.wait(lambda f: created.exists() and "management-save" not in f["anchors"], "creation failed")
        request = json.loads(created.read_text(encoding="utf-8-sig"))
        require(request["no_agent"] and request["script"] == "capacity.py" and request["deliver"] == "local"
                and request["routine_lifetime"] == "review" and request["routine_notify"] == "changes",
                "wrong script-only defaults")
        shot("created")
        window.click("close")
        window.ready()
        # The native notification bridge runs in the isolated runner's PATH.
        notifier = store.parent.parent / "bin" / "notify-send"
        if notifier.parent.is_dir():
            notifier.write_text("#!/bin/sh\nprintf 'default\n'\n", encoding="utf-8")
            notifier.chmod(0o700)
            marker = store.with_name("routine-needs-event.json")
            pending = marker.with_suffix(".writing")
            pending.write_text(json.dumps({
                "routine_id": "morning", "name": "Morning briefing",
                "reason": "The morning briefing needs review.", "needs_you_count": 1,
            }), encoding="utf-8")
            pending.replace(marker)
            window.wait(lambda f: "routine-detail" in f["anchors"],
                        "opening the desktop notification did not select the routine")
            notifier.unlink()
            shot("notification-open")
    except Exception:
        shot("failure")
        raise
