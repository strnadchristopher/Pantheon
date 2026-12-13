"""Disposable native journey: return after time away, manage a routine, discuss a change."""
import json
import time
from datetime import UTC, datetime, timedelta
from pathlib import Path

from parity_driver import apply_rect, require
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
        window.click("noah-home")
        if "rightbar-routines" not in window.read()["anchors"]:
            window.click("rightbar-toggle")
        window.wait(lambda f: "rightbar-routines" in f["anchors"], "Routines tab missing")
        time.sleep(.35)  # Wait for the panel to slide on screen before targeting its tab.
        window.click("rightbar-routines")
        window.click("routine-refresh")
        window.wait(lambda f: "routine-row" in f["anchors"], "No routine inventory")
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
        window.resize("narrow")
        set_appearance(window, "Light")
        shot("compact")
        window.click("noah-discuss")
        window.wait(lambda f: "retry fix" in f["state"]["draft"], "no quoted change in composer")
        shot("discuss")
        window.click("noah-dismiss")
        window.wait(lambda f: [i["id"] for i in snapshot()["items"]] == ["today"], "wrong item dismissed")
        require("retry fix" in window.read()["state"]["draft"], "dismissing an update erased a draft")
        window.click("new-chat")
        window.state(draft="")
        window.click("noah-home")
        window.wait(lambda f: "retry fix" in f["state"]["draft"], "returning to Home lost a draft")
        shot("return")
        window.resize("wide")
        if "rightbar-panel" not in window.read()["anchors"]:
            window.click("rightbar-toggle")
        window.wait(lambda f: "home-expand" in f["anchors"], "Catch up missing")
        time.sleep(.3)
        anchors = window.read()["anchors"]
        x, y, r, b = apply_rect(anchors["home-expand"])
        left, top, right, bottom = apply_rect(anchors["rightbar-panel"])
        require(left <= x < r <= right and top <= y < b <= bottom, "Catch up outside sidebar")
        shot("catch-up")
        window.click("home-expand")
        window.wait(lambda f: "noah-separate" in f["anchors"], "Home did not expand")
        time.sleep(.3)
        require("home-expand" not in window.read()["anchors"], "Catch up stayed after expand")
        window.click("noah-separate")
        window.wait(lambda f: "back-to-home" in f["anchors"] and "afternoon" in f["state"]["draft"],
                    "linked chat did not retain the requested briefing")
        shot("linked")
        window.click("back-to-home")
        window.wait(lambda f: "retry fix" in f["state"]["draft"], "return link overwrote the Home draft")
        window.click("sidebar-settings")
        window.click("settings-tab-1")
        window.click("noah-setting")
        window.ids.key("Escape")
        window.ready()
        window.wait(lambda f: "noah-home" not in f["anchors"], "Home was not hidden")
        window.click("sidebar-settings")
        window.click("settings-tab-1")
        window.click("noah-setting")
        window.ids.key("Escape")
        window.ready()
        window.click("noah-home")
        if "routine-new" not in window.read()["anchors"]:
            window.click("rightbar-routines")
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
    except Exception:
        shot("failure")
        raise
