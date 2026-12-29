"""Disposable native journey: return after time away, manage a routine, discuss a change."""
import json
import time
from datetime import UTC, datetime, timedelta
from pathlib import Path

from parity_driver import Unavailable, apply_rect, require
from shell_acceptance import scroll_rows, set_appearance
from slow_answers import hold, release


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


def repair_sample():
    """Self-repair as Christopher sees it: plain titles, an ask with buttons, a repair in progress, a quiet fix."""
    now = datetime.now(UTC)
    at = (now - timedelta(minutes=12)).isoformat()
    earlier = (now - timedelta(hours=3)).isoformat()
    common = {"state": "active", "notify": "changes", "lifetime": "ongoing", "source": "cron", "mode": "script",
              "last_at": at, "history": []}
    return {"routines": [
        {**common, "id": "guard", "name": "Keep the qBittorrent port open", "slug": "qbittorrent-windscribe-port-guard",
         "about": "Checks every hour that the torrent port is reachable from outside.",
         "schedule": "every 60m", "schedule_text": "Every hour",
         "repair": {"enabled": True},
         "needs_you": {"kind": "ask", "key": "new-port", "source": "script", "at": at,
                       "subject": "Time for a new qBittorrent port", "body": "Get one from Windscribe.",
                       "reason": "Get one from Windscribe.",
                       "note": "It keeps checking every hour and clears this once the port works.",
                       "actions": [{"label": "Open Windscribe", "url": "https://windscribe.com/myaccount"},
                                   {"label": "Check again", "run": True}]}},
        {**common, "id": "digest", "name": "Send the morning news digest", "slug": "news-digest", "mode": "agent",
         "state": "paused", "schedule": "0 7 * * *", "schedule_text": "Every day at 7:00 AM",
         "repair": {"enabled": True, "status": "needs_you", "headline": "Pantheon needs your help", "at": at,
                    "cause": "The news site now asks for a sign-in before it shows headlines.",
                    "session_id": "synthetic-096"},
         "needs_you": {"kind": "ask", "key": "repair", "source": "repair", "at": at,
                       "subject": "Sign in to The Daily again", "body": "The digest can't read headlines until you do.",
                       "reason": "The digest can't read headlines until you do.",
                       "note": "Paused until this is sorted, so it stops spending model time.",
                       "actions": [{"label": "Open The Daily", "url": "https://example.com/login"}]},
         "history": [{"at": at, "status": "repair_needs_you", "summary": "Asked you: Sign in to The Daily again"},
                     {"at": earlier, "status": "repair_investigating",
                      "summary": "Pantheon is looking into why this stopped working."}]},
        {**common, "id": "bookmarks", "name": "Collect X bookmarks", "slug": "X bookmarks → collector",
         "state": "error", "schedule": "every 15m", "schedule_text": "Every 15 minutes",
         "why": "Script exited with code 1\nstderr:\nbookmark-pipeline: source_incomplete",
         "repair": {"enabled": True, "status": "investigating", "headline": "Pantheon is looking into it", "at": at},
         "history": [{"at": at, "status": "repair_investigating",
                      "summary": "Pantheon is looking into why this stopped working."},
                     {"at": at, "status": "failure", "summary": "Script exited with code 1"}]},
        {**common, "id": "backup", "name": "Check the Hyper-Stash vault backup",
         "slug": "hyper-stash-vault-backup-watch", "schedule": "0 9 * * *", "schedule_text": "Every day at 9:00 AM",
         "about": "Makes sure last night's vault backup finished and is fresh.",
         "repair": {"enabled": True, "status": "fixed", "headline": "Fixed by Pantheon", "at": at,
                    "cause": "The backup folder moved to the new disk.",
                    "changed": "Pointed the check at the new folder and ran it again: it passed.",
                    "session_id": "synthetic-096"},
         "history": [{"at": at, "status": "repair_fixed", "summary": "Fixed by Pantheon. The backup folder moved."},
                     {"at": earlier, "status": "repair_verifying",
                      "summary": "Pantheon made a fix and is running it again to check."},
                     {"at": earlier, "status": "failure", "summary": "Script exited with code 2"}]},
        {**common, "id": "long", "name": "Watch the shared family calendar for changes that clash with travel plans "
         "and school pickups", "schedule": "every 30m", "schedule_text": "Every 30 minutes",
         "about": "A very long description that keeps going to show how the row behaves when the text is far "
         "longer than the space it has, at every window size.", "repair": {"enabled": False}},
    ], "items": []}


def slow_ask_journey(window, store, shot, log):
    """Done on a job's ask with the gateway seconds behind, and then the answer lost."""
    store.write_text(json.dumps(repair_sample()), encoding="utf-8")
    window.click("sidebar-routines")
    window.click("routine-refresh")
    window.wait(lambda f: "routine-row-3" in f["anchors"], "the repair routines did not load")
    window.click("routine-row")
    window.wait(lambda f: "routine-ask-done" in f["anchors"], "no Done on the ask")
    hold(log)
    window.click("routine-ask-done")
    window.wait(lambda f: "routine-ask-answered" in f["anchors"] and "routine-ask-done" not in f["anchors"],
                "Done waited for the gateway")
    shot("ask-answered")
    release(log, lost=True)
    window.wait(lambda f: "routine-ask-done" in f["anchors"], "a lost Done did not bring its buttons back")
    shot("ask-lost")
    window.click("routine-ask-done")
    window.wait(lambda f: next(r for r in json.loads(store.read_text(encoding="utf-8"))["routines"]
                               if r["id"] == "guard")["needs_you"] is None, "the second Done did not settle the ask")
    window.click("routine-back")
    window.click("close")
    window.ready()


def repair_journey(window, out, store, shot):
    """Asks, repairs and plain titles at the smallest and the largest window."""
    def snapshot():
        return json.loads(store.read_text(encoding="utf-8"))

    def row(rid):
        return next(r for r in snapshot()["routines"] if r["id"] == rid)

    store.write_text(json.dumps(repair_sample()), encoding="utf-8")
    window.runner.contract["viewports"]["routines-large"] = [1600, 1000]
    for size in ("narrow", "routines-large"):
        for look in ("dark", "light"):
            window.resize(size)
            set_appearance(window, "Light" if look == "light" else "Dark")
            window.click("sidebar-routines")
            window.click("routine-refresh")
            frame = window.wait(lambda f: "routine-row-3" in f["anchors"], "the repair routines did not load")
            shot(f"repair-list-{size}-{look}")
            window.click("routine-row")
            frame = window.wait(lambda f: "routine-ask" in f["anchors"], "the ask card is missing")
            require("routine-ask-action-0" in frame["anchors"] and "routine-ask-done" in frame["anchors"],
                    "the ask's buttons are missing")
            shot(f"repair-ask-{size}-{look}")
            window.click("routine-back")
            window.click("close")
            window.ready()
    set_appearance(window)
    window.resize("narrow")
    window.click("sidebar-routines")
    window.click("routine-row")
    window.wait(lambda f: "routine-ask-done" in f["anchors"], "no Done on the ask")
    window.click("routine-ask-done")
    window.wait(lambda f: row("guard")["needs_you"] is None, "Done did not settle the ask")
    window.click("routine-back")
    for rid, probe_id, name in (("bookmarks", "routine-repair", "repairing"), ("backup", "routine-repair", "fixed"),
                                ("digest", "routine-ask", "paused-ask")):
        index = [r["id"] for r in ordered(snapshot())].index(rid)
        reveal(window, f"routine-row-{index}")
        window.click(f"routine-row-{index}")
        window.wait(lambda f: probe_id in f["anchors"], f"{name}: {probe_id} missing")
        shot(f"repair-{name}")
        window.click("routine-back")
    window.click("close")
    window.ready()


def reveal(window, key):
    """Scroll the page until `key` can be clicked."""
    for _ in range(20):
        frame = window.read()
        rect = apply_rect(frame["anchors"][key]) if key in frame["anchors"] else None
        page = apply_rect(frame["anchors"]["page"])
        # The page's title row stays above the scroller.
        above = rect and rect[1] < page[1] + 104
        if rect and not above and rect[3] <= page[3] - 8:
            return
        scroll_rows(window, (round((page[0] + page[2]) / 2), round(page[3] - 40)), 1, button=4 if above else 5)
        time.sleep(.1)
    raise Unavailable(f"{key} never scrolled into the page")


def ordered(snapshot):
    """Rows in the order the list paints them: needs you, active, paused & finished."""
    def group(r):
        need = r.get("needs_you")
        repairing = (r.get("repair") or {}).get("status") in ("investigating", "verifying")
        if need or (r["state"] == "error" and not repairing) or r.get("review"):
            return 0
        return 2 if r["state"] in ("paused", "finished") else 1
    return sorted(snapshot["routines"], key=group)


def ask_notification_journey(window, store):
    """`routines.needs_you` refreshes the Routines view. It raises nothing and opens nothing by itself."""
    notifier = store.parent.parent / "bin" / "notify-send"
    if not notifier.parent.is_dir():
        return
    marker = store.with_name("routine-needs-event.json")
    pending = marker.with_suffix(".writing")
    said = store.with_name("notify-args.txt")
    notifier.write_text(f"#!/bin/sh\nprintf '%s\\n' \"$@\" > {said}\nprintf 'default\\n'\n",
                        encoding="utf-8")
    notifier.chmod(0o700)
    pending.write_text(json.dumps({
        "routine_id": "morning", "name": "Time for a new qBittorrent port", "kind": "ask",
        "subject": "Time for a new qBittorrent port", "body": "Get one from Windscribe.",
        "title": "Keep the qBittorrent port open", "reason": "Get one from Windscribe.",
        "needs_you_count": 1}), encoding="utf-8")
    pending.replace(marker)
    window.wait(lambda f: not marker.exists(), "the fixture did not send the routine event")
    time.sleep(1)
    require(not said.exists(), "a routine event raised its own desktop notification")
    require("routine-detail" not in window.read()["anchors"], "a routine event opened the routine by itself")
    notifier.unlink()


def save_refused(window):
    """Save a schedule the gateway refuses; the editor stays open and explains why.

    Save is disabled while any routine request is in flight, so wait for it to be enabled, and click
    once more if the first click landed on a disabled button (the step was flaky on beta)."""
    enabled = lambda f: not (f["anchors"].get("routine-edit-save", {}).get("ax") or {}).get("disabled", False)
    for attempt in range(2):
        window.wait(enabled, "Save stayed disabled")
        window.click("routine-edit-save")
        try:
            window.wait(lambda f: "routine-input-error" in f["anchors"], "no error yet")
            return
        except Unavailable:
            if attempt:
                raise Unavailable("a refused schedule did not leave the editor open and explain the error")


def check_replaces_chat(window, out, shot):
    """The page stands in for the sessions on their own clear surface: a chat still drawn under it
    would read through the glass, so with a busy chat open none of it may be painted."""
    from shell_acceptance import reveal_row, walglass_theme
    reveal_row(window, "stored:synthetic-096")
    window.click("stored:synthetic-096")
    frame = window.wait(lambda f: f["state"].get("session") == "synthetic-096" and "composer" in f["anchors"],
                        "busy chat did not open")
    chat = {"composer", "chat", "transcript"} & set(frame["anchors"])
    for look in ("dark", "light"):
        if look == "dark":
            walglass_theme(window, out, True)
        else:
            set_appearance(window, "Light", True)
        window.click("sidebar-routines")
        frame = window.wait(lambda f: "routine-row" in f["anchors"] and "page" in f["anchors"],
                            f"Routines did not open in {look} glass")
        shot(f"glass-{look}")
        require(not chat & set(frame["anchors"]), f"the chat is drawn under the page in {look} glass: "
                f"{sorted(chat & set(frame['anchors']))}")
        window.click("close")
        window.ready()
        require("composer" in window.read()["anchors"], "the chat did not come back")
    set_appearance(window)
    window.click("sidebar-routines")
    window.wait(lambda f: "routine-row" in f["anchors"], "Routines did not reopen after the glass check")


def job_chat_journey(window, shot):
    """Each job's page has its own full chat: it sends, keeps its words, and gives the keys back."""
    window.resize("wide")
    before = window.read()["state"]["session"]
    window.click("sidebar-routines")
    window.wait(lambda f: "routine-row" in f["anchors"], "No routine inventory")
    window.click("routine-row")
    frame = window.wait(lambda f: "job-chat-intro" in f["anchors"] and "composer" in f["anchors"],
                        "the job's page has no chat")
    require(frame["state"]["session"] == "job-chat-morning", "the wrong chat is on the job's page")
    require("routine-toggle" in frame["anchors"], "the job's details left the page")
    window.wait(lambda f: f["state"]["draftFocused"], "typing does not go to the job's chat")
    shot("chat-new")
    window.ids.type_ascii("why did it fail")
    window.ids.key("Return")
    said = lambda f: ["user", "why did it fail"] in f["state"]["messages"] and not f["state"]["running"]
    window.wait(lambda f: said(f) and f["state"]["messages"][-1][0] == "assistant", "the job chat did not answer")
    shot("chat-answered")
    window.click("draft")
    window.ids.type_ascii("half a thought")
    window.click("routine-back")
    window.wait(lambda f: f["state"]["session"] == before, "the earlier chat did not get the keys back")
    # Another job has another chat; the first one is as it was left, unsent words included.
    window.click("routine-row-1")
    window.wait(lambda f: (f["state"]["session"] or "").startswith("job-chat-")
                and f["state"]["session"] != "job-chat-morning" or "job-chat" not in f["anchors"],
                "the second job shows the first job's chat")
    window.click("routine-back")
    window.click("routine-row")
    window.wait(lambda f: said(f) and f["state"]["draft"] == "half a thought", "the job's chat was not kept")
    shot("chat-kept")
    window.resize("narrow")
    window.wait(lambda f: "job-view-chat" in f["anchors"] and "composer" not in f["anchors"],
                "a narrow page did not fold the chat away")
    window.click("job-view-chat")
    window.wait(lambda f: "composer" in f["anchors"], "the narrow page's Chat tab is empty")
    shot("chat-narrow")
    window.click("job-view-details")
    window.wait(lambda f: "routine-toggle" in f["anchors"], "the narrow page's Details tab is empty")
    window.click("routine-back")
    window.click("close")
    window.ready()
    require(window.read()["state"]["session"] == before, "closing Jobs left the job's chat active")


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
        job_chat_journey(window, shot)
        # The self-repair steps first: a later step (a refused schedule) is red on beta too.
        ask_notification_journey(window, store)
        slow_ask_journey(window, store, shot, Path(log))
        repair_journey(window, out, store, shot)
        store.write_text(json.dumps(sample()), encoding="utf-8")
        window.resize("wide")
        set_appearance(window)
        window.click("sidebar-routines")
        window.wait(lambda f: "routine-row" in f["anchors"], "No routine inventory")
        shot("home")
        check_replaces_chat(window, out, shot)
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
        reveal(window, "routine-care")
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
        save_refused(window)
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
    except Exception:
        shot("failure")
        raise
