"""Jobs, Artifacts, the Daily recap and the Fleet over the session area: populated, empty, loading and failed, in each look."""
import base64
import json
import os
import struct
import time
import zlib
from datetime import UTC, datetime, timedelta
from pathlib import Path

from parity_driver import require
from routines_acceptance import ordered, reveal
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
         "care": {"enabled": False, "calls": 4, "tokens": 2781, "budget": 10000, "can_undo": True}},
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
        {"next": None, "days": [{
            # A day read as what was asked for (`work`).
            **day("2026-01-02", "Friday, January 2", "Planned the balcony and set up its watering.", []),
            "asked": 3, "shipped": 1,
            "projects": [{"id": None, "name": "Garden", "results": [], "asks": [{
                "id": "goal:garden:Balcony", "title": "Balcony garden", "kind": "new", "state": "done",
                "asked": "Plan the balcony beds and have them watered every morning.", "asked_at": 1.0,
                "line": "Three beds fit, with room for the chair, and they are watered every morning at 8.",
                "how": "Open the watering job to change the time.",
                "results": [result("Plan the balcony beds", "Three beds fit."),
                            result("Set up the watering job", "It runs every morning at 8.")]}]}],
            "open": [{"title": "Order the seeds", "asked": "Order tomato and basil seeds.", "asked_at": 1.0,
                      "session_id": "synthetic-096", "project_id": None, "project_name": "Garden"}]}]},
    ]


def picture(top, bottom, width=640, height=400):
    """A small landscape as a PNG data URL: a sky, a sun and two hills."""
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        sky = [round(a + (b - a) * y / height) for a, b in zip(top, bottom)]
        for x in range(width):
            near, far = y > 300 + (x - 180) ** 2 / 900, y > 250 + (x - 470) ** 2 / 700
            sun = (x - 450) ** 2 + (y - 110) ** 2 < 1600
            rows += bytes([c // 3 for c in top] if near else [c // 2 for c in top] if far
                          else (255, 244, 214) if sun else sky)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b""))
    return "data:image/png;base64," + base64.b64encode(png).decode()


def artifacts_sample(root):
    """Two pages of what threads made; the report and the notes are files that open."""
    root.mkdir(exist_ok=True)
    (root / "report.html").write_text("<h1>Search is 4x faster</h1>", encoding="utf-8")
    (root / "notes.md").write_text("# Balcony notes\n\nThree beds fit.", encoding="utf-8")
    looks = [picture((70, 110, 190), (240, 190, 150)), picture((40, 120, 110), (220, 230, 190)),
             picture((130, 70, 140), (250, 170, 140), height=900)]
    made = [("report", "Search is 4x faster", "Search recipes by ingredient", "report.html"),
            ("image", "Balcony at sunrise, final layout with the long planter", "Plan the balcony beds", "a.png"),
            ("web_app", "Seed calendar", "Plan the balcony beds", "calendar.html"),
            ("image", "Recipe card, second look", "Import the handwritten cards", "b.png"),
            ("file", "Balcony notes", "Plan the balcony beds", "notes.md"),
            ("image", "Reading nook", "Compare e-reader sizes", "c.png"),
            *(("image", f"Study {n}", "Import the handwritten cards", f"s{n}.png") for n in range(8))]
    return [{"id": f"made-{at}", "kind": kind, "title": title, "thread": thread, "path": str(root / name),
             "session_id": "synthetic-096", "size": 2048, "created_at": time.time() - 5400 * (at + 1),
             "picture": looks[at % 3]} for at, (kind, title, thread, name) in enumerate(made)]


def journey(window, out, log):
    made = Path(log).with_name("artifacts.json")
    sample = artifacts_sample(Path(log).with_name("made"))
    jobs = Path(log).with_name("routines.json")
    results = Path(log).with_name("results.json")
    fleet_word = Path(log).with_name("fleet.txt")
    window.runner.contract["viewports"].update({"pages": [1440, 900], "pages-large": [1600, 1000]})

    def shot(name):
        window.ids.move(0, 0)
        time.sleep(.35)
        window.png(out / f"pages-{name}.png")
        (out / f"pages-{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")

    def seed(full):
        jobs.write_text(json.dumps(jobs_sample() if full else {"routines": [], "items": []}), encoding="utf-8")
        results.write_text(json.dumps(results_sample() if full else [{"next": None, "days": []}]), encoding="utf-8")
        made.write_text(json.dumps(sample if full else []), encoding="utf-8")
        fleet_word.write_text("" if full else "empty", encoding="utf-8")

    def show(page, anchor=None):
        window.click("sidebar-artifacts" if page == "results" else f"sidebar-{page}")
        if page == "results":
            window.wait(lambda f: "artifacts-recap" in f["anchors"], "Artifacts did not open")
            window.click("artifacts-recap")
            window.wait(lambda f: "results-artifacts" in f["anchors"], "the daily recap did not open")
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

    # ``PARITY_PAGES_PART=looks`` or ``states`` runs one half, so two lanes can run them side by side.
    part = os.environ.get("PARITY_PAGES_PART")
    try:
        for size in ("pages", "narrow", "pages-large") if part != "states" else ():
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
                    show("artifacts", "artifact-card-0" if full else None)
                    time.sleep(1)  # The pictures arrive after the cards.
                    shot(f"artifacts-{state}-{size}-{name}")
                    leave()
                    show("results")
                    if full:
                        window.wait(lambda f: "result-row-0" in f["anchors"], "no results")
                    shot(f"results-{state}-{size}-{name}")
                    leave()
                    show("fleet", "fleet-archie-open")
                    shot(f"fleet-{state}-{size}-{name}")
                    leave()
        if part != "looks" and os.environ.get("PARITY_PAGES_BEFORE") != "1":
            artifacts(window, made, sample, seed, show, leave, look, shot)
            fleet(window, fleet_word, seed, show, leave, look, shot)
            states(window, jobs, results, seed, show, leave, look, shot)
    except Exception:
        shot("failure")
        raise


def artifacts(window, made, sample, seed, show, leave, look, shot):
    """Open what threads made, go to the thread, narrow the list, and recover from a failure."""
    window.resize("pages")
    look("dark")
    seed(True)
    cards = lambda f: [key for key in f["anchors"] if key.startswith("artifact-card-")]
    show("artifacts", "artifact-card-0")
    window.click("artifact-card-0")
    window.wait(lambda f: f["state"]["files"]["opened"] == [sample[0]["path"], False], "the report did not open")
    window.click("artifact-card-4")
    window.wait(lambda f: "file-viewer" in f["anchors"], "the notes did not open")
    time.sleep(.5)
    shot("artifact-notes")
    window.ids.key("Escape")
    window.wait(lambda f: "file-viewer" not in f["anchors"] and "page" in f["anchors"],
                "closing the file did not return to Artifacts")
    window.click("artifact-card-1")
    window.wait(lambda f: "file-viewer" in f["anchors"], "the image did not open")
    time.sleep(.5)
    shot("artifact-image")
    window.ids.key("Escape")
    window.wait(lambda f: "file-viewer" not in f["anchors"], "the image did not close")
    window.click("artifacts-kind-3")
    window.wait(lambda f: len(cards(f)) == 1, "Reports did not narrow to the one report")
    shot("artifacts-reports")
    window.click("artifacts-kind-0")
    window.wait(lambda f: len(cards(f)) > 1, "All did not bring the rest back")
    window.click("artifacts-search")
    window.ids.type_ascii("nook")
    window.wait(lambda f: len(cards(f)) == 1, "search did not find the one match")
    window.ids.type_ascii("zzz")
    window.wait(lambda f: not cards(f), "search kept what does not match")
    shot("artifacts-no-match")
    for _ in "nookzzz":
        window.ids.key("BackSpace")
    window.wait(lambda f: len(cards(f)) > 1, "clearing the search did not bring the rest back")
    leave()
    made.write_text("fail", encoding="utf-8")
    show("artifacts", "artifacts-retry")
    require("artifact-card-0" in window.read()["anchors"], "a failed read dropped the artifacts it had")
    shot("artifacts-failed")
    seed(True)
    window.click("artifacts-retry")
    window.wait(lambda f: "artifacts-retry" not in f["anchors"], "Try again did not recover")
    window.click("artifact-thread-0")
    window.wait(lambda f: "page" not in f["anchors"] and f["state"].get("session") == "synthetic-096",
                "an artifact did not open its thread")


def fleet(window, word, seed, show, leave, look, shot):
    """Pause a computer and let it go, be refused, recover from a failed read, and open the chat work belongs to."""
    window.resize("pages")
    look("dark")
    seed(True)
    show("fleet", "fleet-archie-open")
    require({"fleet-sonnet-in-use", "fleet-haiku-down", "fleet-noah-open", "fleet-waiting-0"} <= set(window.read()["anchors"]),
            "a computer or the waiting work is missing")
    window.click("fleet-archie-pause")
    window.wait(lambda f: {"fleet-archie-paused", "fleet-archie-resume"} <= set(f["anchors"]), "Pause did not show")
    shot("fleet-paused")
    window.click("fleet-archie-resume")
    window.wait(lambda f: "fleet-archie-open" in f["anchors"], "Resume did not show")
    word.write_text("refuse", encoding="utf-8")
    window.click("fleet-archie-pause")
    window.wait(lambda f: {"fleet-archie-refused", "fleet-archie-open"} <= set(f["anchors"]),
                "a refused pause did not go back and say so")
    shot("fleet-refused")
    word.write_text("fail", encoding="utf-8")
    window.wait(lambda f: "fleet-retry" in f["anchors"], "a failed read did not say so")
    require("fleet-archie-open" in window.read()["anchors"], "a failed read dropped the computers it had")
    shot("fleet-failed")
    word.write_text("", encoding="utf-8")
    window.click("fleet-retry")
    window.wait(lambda f: "fleet-retry" not in f["anchors"], "Try again did not recover")
    window.click("fleet-work-chart")
    window.wait(lambda f: "page" not in f["anchors"] and f["state"].get("session") == "synthetic-096",
                "the work did not open its chat")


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
    rows = json.loads(jobs.read_text(encoding="utf-8"))
    resume = f"routine-card-{[r['id'] for r in ordered(rows)].index('tickets')}-resume"
    reveal(window, resume)
    window.click(resume)
    window.wait(lambda f: row("tickets")["state"] == "active", "Resume on the card did not resume the job")
    settings(window, jobs, row, shot)
    keyboard(window, shot)
    window.click("routine-new")
    window.wait(lambda f: "management-routine-script" in f["anchors"], "creation form missing")
    shot("job-new")
    leave()
    results.write_text(json.dumps([{"next": None, "days": [
        {"day": "2026-01-05", "label": "Today", "summary": "", "pending": True, "projects": []}]}]), encoding="utf-8")
    show("results")
    shot("results-loading")
    leave()
    # A failed read says so and offers another try; the next one recovers.
    results.write_text("fail", encoding="utf-8")
    show("results", "results-retry")
    shot("results-failed")
    results.write_text(json.dumps(results_sample()), encoding="utf-8")
    window.click("results-retry")
    window.wait(lambda f: "result-row-0" in f["anchors"] and "results-retry" not in f["anchors"],
                "Try again did not recover")
    leave()
    results.write_text("fail", encoding="utf-8")
    show("results", "results-retry")
    require("result-row-0" in window.read()["anchors"], "a failed read dropped the results it had")
    shot("results-kept-after-failure")
    results.write_text(json.dumps(results_sample()), encoding="utf-8")
    window.click("results-retry")
    window.wait(lambda f: "results-retry" not in f["anchors"], "Try again did not recover")
    # Every day loads on its own when there is room for it.
    window.wait(lambda f: "result-row-6" in f["anchors"], "the older day was not read")
    window.click("result-row-0")
    window.wait(lambda f: "page" not in f["anchors"] and f["state"].get("session") == "synthetic-096",
                "a result did not open its chat")
    require("page" not in window.read()["anchors"], "the recap stayed over the chat it opened")


def settings(window, jobs, row, shot):
    """Everything a job's own page can change, and the chats it links to."""
    def index(rid):
        return [r["id"] for r in ordered(json.loads(jobs.read_text(encoding="utf-8")))].index(rid)

    def open_job(rid):
        key = f"routine-row-{index(rid)}"
        reveal(window, key)
        window.click(key)
        window.wait(lambda f: "routine-detail" in f["anchors"], f"{rid} did not open")

    def press(key, done, why):
        window.wait(lambda f: key in f["anchors"], f"{key} is missing")
        reveal(window, key)
        window.click(key)
        window.wait(lambda f: done(), why)

    library = lambda: row("library")
    open_job("library")
    press("routine-controls", lambda: True, "")
    press("routine-keep", lambda: library()["review_at"].startswith("2026-02"), "Renew did not renew")
    press("routine-undo", lambda: not library()["care"]["can_undo"], "Undo repair did not undo")
    press("routine-self-repair", lambda: not library()["repair"]["enabled"], "Self-repair did not turn off")
    press("routine-self-repair", lambda: library()["repair"]["enabled"], "Self-repair did not turn on")
    press("routine-care", lambda: library()["care"]["enabled"], "Failure review did not turn on")
    press("routine-budget", lambda: "routine-budget-field" in window.read()["anchors"], "no token limit editor")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("25000")
    shot("job-settings")
    press("routine-budget-save", lambda: library()["care"]["budget"] == 25000, "the token limit did not save")
    press("routine-lifetime-ongoing", lambda: library()["lifetime"] == "ongoing", "the review policy did not change")
    window.click("routine-back")
    # A job nobody is fixing offers the repair on its card.
    rows = json.loads(jobs.read_text(encoding="utf-8"))
    next(r for r in rows["routines"] if r["id"] == "photos")["repair"] = {"enabled": True}
    jobs.write_text(json.dumps(rows), encoding="utf-8")
    window.click("routine-refresh")
    window.wait(lambda f: "routine-card-0-repair" in f["anchors"], "the stopped job does not offer a repair")
    shot("jobs-stopped")
    press("routine-card-0-repair", lambda: row("photos")["repair"].get("status") == "investigating",
          "Let Pantheon fix it did not start a repair")
    window.wait(lambda f: "routine-card-0-repair" not in f["anchors"], "the job still waits on the person")
    open_job("weather")
    window.click("routine-outcome-0")
    window.wait(lambda f: "page" not in f["anchors"] and f["state"].get("session") == "synthetic-096",
                "a past run did not open its chat")
    window.click("sidebar-routines")
    window.wait(lambda f: "routine-row" in f["anchors"] or "routine-detail" in f["anchors"], "Jobs did not reopen")


def keyboard(window, shot):
    """The page without a mouse, and without the sidebar beside it."""
    showing = lambda key: lambda f: key in f["anchors"]
    window.click("sidebar-routines")  # Closed and opened again: the page has the keys.
    window.ready()
    window.click("sidebar-routines")
    window.wait(showing("routine-row"), "Jobs did not open")
    for _ in range(3):  # Refresh, New job, the first card.
        window.ids.key("Tab")
    shot("jobs-keyboard")
    window.ids.key("Return")
    window.wait(showing("routine-detail"), "Enter on a focused card did not open its job")
    window.ids.key("Escape")
    window.wait(lambda f: "routine-row" in f["anchors"] and "routine-detail" not in f["anchors"],
                "Escape did not go back to the jobs")
    window.ids.key("d", "Control_L")
    window.wait(showing("page-show-sidebar"), "no way back to the hidden sidebar")
    shot("jobs-no-sidebar")
    window.click("page-show-sidebar")
    window.wait(lambda f: "page-show-sidebar" not in f["anchors"], "the sidebar did not come back")
    time.sleep(.3)
    window.ids.key("Escape")
    window.ready()
    require("page" not in window.read()["anchors"], "Escape did not close the jobs")
    window.click("sidebar-routines")
    window.wait(showing("routine-row"), "Jobs did not open again")
