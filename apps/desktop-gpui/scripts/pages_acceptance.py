"""Jobs and Results over the session area: populated, empty, loading and failed, in each look."""
import json
import os
import time
from datetime import UTC, datetime, timedelta
from pathlib import Path

from parity_driver import require
from shell_acceptance import set_appearance, walglass_theme


def jobs_sample():
    now = datetime.now(UTC)

    def ago(**span):
        return (now - timedelta(**span)).isoformat()

    def ahead(**span):
        return (now + timedelta(**span)).isoformat()

    common = {"state": "active", "notify": "changes", "lifetime": "ongoing", "source": "cron", "mode": "script",
              "last_at": ago(minutes=40), "history": [], "repair": {"enabled": True}}
    return {"routines": [
        {**common, "id": "plants", "name": "Water the balcony plants", "schedule_text": "Every day at 8:00 AM",
         "schedule": "0 8 * * *", "about": "Checks the soil sensors and runs the pump when they read dry.",
         "needs_you": {"kind": "ask", "key": "tank", "source": "script", "at": ago(minutes=12),
                       "subject": "Refill the water tank", "body": "The tank reads 4%. The pump is off until it's filled.",
                       "reason": "The tank reads 4%.", "note": "It checks again every hour.",
                       "actions": [{"label": "Open sensor page", "url": "https://example.com/sensors"},
                                   {"label": "Check again", "run": True}]}},
        {**common, "id": "library", "name": "Library due dates", "schedule_text": "Weekdays at 9:00 AM",
         "schedule": "0 9 * * 1-5", "about": "Lists the books due back this week.", "mode": "agent",
         "review": "This job has run for 30 days. Is it still useful?", "lifetime": "review",
         "care": {"enabled": False, "calls": 4, "tokens": 2781, "budget": 10000, "can_undo": False}},
        {**common, "id": "photos", "name": "Sort new photos", "schedule_text": "Every 15 minutes",
         "schedule": "every 15m", "state": "error", "why": "Script exited with code 1",
         "repair": {"enabled": True, "status": "investigating", "headline": "Pantheon is looking into it",
                    "at": ago(minutes=3)},
         "history": [{"at": ago(minutes=3), "status": "failure", "summary": "Script exited with code 1"}]},
        {**common, "id": "weather", "name": "Morning weather", "schedule_text": "Every day at 6:30 AM",
         "schedule": "30 6 * * *", "about": "Sends the day's forecast when rain is likely.", "next_at": ahead(hours=9),
         "history": [{"at": ago(hours=5), "status": "change", "summary": "Rain after 3 PM. Sent the forecast.",
                      "session_id": "synthetic-096"}]},
        {**common, "id": "index", "name": "Rebuild the recipe index", "schedule_text": "Every Sunday at 2:00 AM",
         "schedule": "0 2 * * 0", "state": "running", "about": "Rebuilds search over the recipe folder."},
        {**common, "id": "disk", "name": "Disk space", "schedule_text": "Every 6 hours", "schedule": "every 6h",
         "about": "Warns when a drive passes 85% full.", "next_at": ahead(hours=2)},
        {**common, "id": "tickets", "name": "Concert tickets", "schedule_text": "Every hour", "schedule": "every 60m",
         "state": "paused", "about": "Watches for returned tickets."},
        {**common, "id": "move", "name": "Moving checklist", "schedule_text": "Once", "schedule": "once",
         "state": "finished", "lifetime": "once", "about": "Reminded you two days before the move."},
    ], "items": []}


def results_sample():
    def result(title, outcome, pr=None):
        return {"session_id": "synthetic-096", "title": title, "outcome": outcome, "pr": pr}

    def day(key, label, summary, projects):
        return {"day": key, "label": label, "summary": summary, "pending": False,
                "projects": [{"id": None, "name": name, "results": rows} for name, rows in projects]}

    return [
        {"next": "2026-01-03", "days": [
            day("2026-01-05", "Today", "The recipe search went live and the garden sensors report again.", [
                ("Recipe box", [
                    result("Search recipes by ingredient", "Search is live and answers in under a second.", 41),
                    result("Import the handwritten cards", "38 of 40 cards imported. Two need a clearer photo.", 40)]),
                ("Garden", [result("Fix the soil sensors", "All four sensors report every ten minutes.")])]),
            day("2026-01-04", "Yesterday", "A quiet day: the reading list was cleaned up.", [
                ("Reading list", [
                    result("Remove duplicate books", "Removed 12 duplicates and kept your notes.", 17),
                    result("Compare e-reader sizes", "The 7 inch model fits your coat pocket.")])])]},
        {"next": None, "days": [
            day("2026-01-02", "Friday, January 2", "Planned the balcony and set up its watering.", [
                ("Garden", [result("Plan the balcony beds", "Three beds fit, with room for the chair."),
                            result("Set up the watering job", "It runs every morning at 8.")])])]},
    ]


def journey(window, out, log):
    jobs = Path(log).with_name("routines.json")
    results = Path(log).with_name("results.json")
    window.runner.contract["viewports"].update({"pages": [1440, 900], "pages-large": [1600, 1000]})

    def shot(name):
        window.ids.move(0, 0)
        time.sleep(.35)
        window.png(out / f"pages-{name}.png")
        (out / f"pages-{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")

    def seed(full):
        jobs.write_text(json.dumps(jobs_sample() if full else {"routines": [], "items": []}), encoding="utf-8")
        results.write_text(json.dumps(results_sample() if full else [{"next": None, "days": []}]), encoding="utf-8")

    def show(page, anchor=None):
        window.click(f"sidebar-{page}")
        window.wait(lambda f: "page" in f["anchors"] and (anchor is None or anchor in f["anchors"]),
                    f"{page} did not open")
        time.sleep(.5)  # The read this opening starts replaces what the last one left.

    def leave():
        window.click("close")
        window.ready()

    def look(name):
        if name == "glass-dark":
            walglass_theme(window, out, True)
        else:
            set_appearance(window, "Light" if name.endswith("light") else "Dark", name.startswith("glass"))

    try:
        for size in ("pages", "narrow", "pages-large"):
            window.resize(size)
            looks = ("dark", "light", "glass-dark", "glass-light") if size == "pages" else ("dark",)
            for name in looks:
                look(name)
                for full in (True, False):
                    seed(full)
                    state = "full" if full else "empty"
                    show("routines", "routine-row" if full else None)
                    window.click("routine-refresh")
                    time.sleep(.5)
                    shot(f"jobs-{state}-{size}-{name}")
                    leave()
                    show("results")
                    if full:
                        window.wait(lambda f: "result-row-0" in f["anchors"], "no results")
                    shot(f"results-{state}-{size}-{name}")
                    leave()
        if os.environ.get("PARITY_PAGES_BEFORE") != "1":
            states(window, jobs, results, seed, show, leave, look, shot)
    except Exception:
        shot("failure")
        raise


def states(window, jobs, results, seed, show, leave, look, shot):
    """What the pages do beyond drawing: act from the list, recover from a failure, open a chat."""
    window.resize("pages")
    look("dark")
    seed(True)

    def row(rid):
        return next(r for r in json.loads(jobs.read_text(encoding="utf-8"))["routines"] if r["id"] == rid)

    show("routines", "routine-row")
    window.click("routine-refresh")
    time.sleep(.5)
    window.click("routine-row")
    window.wait(lambda f: "routine-ask" in f["anchors"], "the ask is missing from the job")
    shot("job-detail")
    window.click("routine-controls")
    time.sleep(.3)
    shot("job-controls")
    window.click("routine-back")
    window.click("routine-card-0-done")
    window.wait(lambda f: row("plants")["needs_you"] is None, "Done on the card did not settle the ask")
    window.click("routine-card-0-keep")
    window.wait(lambda f: row("library")["review"] is None, "Keep running on the card did not renew the job")
    window.click("routine-new")
    window.wait(lambda f: "management-routine-script" in f["anchors"], "creation form missing")
    shot("job-new")
    leave()
    # A failed read says so and offers another try; the next one recovers.
    results.write_text("fail", encoding="utf-8")
    show("results", "results-retry")
    shot("results-kept-after-failure")
    results.write_text(json.dumps(results_sample()), encoding="utf-8")
    window.click("results-retry")
    window.wait(lambda f: "result-row-0" in f["anchors"] and "results-retry" not in f["anchors"],
                "Try again did not recover")
    # Every day loads on its own when there is room for it.
    window.wait(lambda f: "result-row-6" in f["anchors"], "the older day was not read")
    window.click("result-row-0")
    window.wait(lambda f: "page" not in f["anchors"] and f["state"].get("session") == "synthetic-096",
                "a result did not open its chat")
    require("page" not in window.read()["anchors"], "Results stayed over the chat it opened")
