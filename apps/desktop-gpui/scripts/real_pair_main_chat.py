"""Real-pair step: the main agent's chat holds the person, the agent and nothing else (``real_pair_acceptance.py``).

*pair* is the running journey module. Every word here is synthetic."""
import json
import os
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

NOTICE = ("[Agent messages. This is from the gateway, not the user. Messages from Ada (@session:synthetic-ada) to Kim "
          "are being held, because they have gone back and forth 12 times. Reply [SILENT].]")
LONG = """The tide table is ready. I kept the format small, so it reads the same on a phone.

Each row holds a station, the hour and the height. The reader skips blank lines and stops at the first bad one, with its line number.

```python
def read_tides(path):
    rows = []
    for number, line in enumerate(path.read_text().splitlines(), 1):
        if not line.strip():
            continue
        station, hour, height = line.split(",")
        rows.append((station, int(hour), float(height)))
    return rows
```

| Station | High | Low |
| --- | --- | --- |
| North pier | 04:10 | 10:25 |
| Lighthouse | 04:32 | 10:51 |

Next I would add the moon phase, which explains the big swings."""
WORDY = ("If the weather turns before noon, move the ferry to the later sailing and tell the cafe we will be an hour late, "
         "then ask whether the table by the window is still free and book the walk to the lighthouse for the next dry morning.")
# A wallpaper's palette, invented here: the person's own is never read.
WALLPAPER = {"background": "#17130f", "surface": "#241d17", "foreground": "#efe6da", "accent": "#f0a860",
             "selection_text": "#17130f", "selection_contrast": 8.0, "worst_case_body_contrast": 9.0}
BOARD = [{"type": "heading", "text": "Harbour today"},
         {"type": "tiles", "items": [{"title": "High tide", "note": "04:10"}, {"title": "Low tide", "note": "10:25"},
                                     {"title": "Wind", "note": "Light, from the west"}]}]

PROJECT = {"project": "p", "name": "Harbour", "manager_session": "synthetic-pm"}
REPORTS = [{"session": "synthetic-a", "title": "Paint the pier", "phase": "started", "recap": "QUIET-START"},
           {"session": "synthetic-a", "title": "Paint the pier", "phase": "finished", "outcome": "completed",
            "recap": "QUIET-DONE Did it fail? No."},
           {**PROJECT, "kind": "finished", "line": "QUIET-PROJECT the pier is painted."}]
ASKS = [{"session": "synthetic-b", "title": "Mend the net", "phase": "blocked", "recap": "SHOWN-ASK Which twine?"},
        {"session": "synthetic-c", "title": "Tar the boat", "phase": "finished", "outcome": "attention",
         "recap": "SHOWN-FAILED The tar ran out."},
        {**PROJECT, "kind": "needs_you", "line": "SHOWN-PROJECT Which colour for the gate?"}]
SHOWN = ("SHOWN-ASK", "SHOWN-FAILED", "SHOWN-PROJECT")


def record(path, seconds):
    """Film the compositor's own output; None where the run has no private PipeWire to carry it.

    Grabbing the X11 window instead yields a still: the client's frames bypass Xwayland."""
    if not (Path(os.environ["XDG_RUNTIME_DIR"]) / "pipewire-0").exists():
        return None
    return subprocess.Popen(["timeout", "-s", "INT", str(seconds), "gst-launch-1.0", "-e", "pipewiresrc",
                             "target-object=gamescope", "do-timestamp=true", "!", "videoconvert", "!",
                             "x264enc", "pass=quant", "quantizer=14", "speed-preset=ultrafast", "!",
                             "h264parse", "!", "mpegtsmux", "!", "filesink", f"location={path}"], stdout=sys.stderr, stderr=sys.stderr)


def distinct_frames(path):
    out = subprocess.run(["ffmpeg", "-v", "error", "-i", str(path), "-f", "framemd5", "-"],
                         capture_output=True, text=True, check=False, timeout=60).stdout
    return len({line.rsplit(",", 1)[-1] for line in out.splitlines() if not line.startswith("#")})


def stored_notices(home):
    """The held-message notices the gateway wrote to its own database."""
    base = sqlite3.connect(f"file:{home / 'state.db'}?mode=ro", uri=True)
    try:
        return base.execute("select display_kind from messages where role = 'user' and content like ?",
                            ("%Messages from Ada%being held%",)).fetchall()
    finally:
        base.close()


def stored_reports(home):
    """How many task and project lines the gateway wrote to its own database."""
    base = sqlite3.connect(f"file:{home / 'state.db'}?mode=ro", uri=True)
    try:
        return base.execute("select count(*) from messages where role = 'assistant' and "
                            "(content like '%QUIET-%' or content like '%SHOWN-%')").fetchone()[0]
    finally:
        base.close()


def finishing(w, pair, text, answer):
    """Send *text*: the newest reply bubble's edges with all its words on screen, just before it finished and after."""
    pair.send(w, text, reply=False)
    seen, deadline = [], time.monotonic() + 60
    while time.monotonic() < deadline:
        frame = w.read()
        if frame:
            state, bubble = frame["state"], frame["anchors"].get("chat-reply-bubble")
            if not state["running"] and state["messages"] and answer in state["messages"][-1][1]:
                break
            if bubble and answer in state["stream"]:
                seen.append(bubble["rect"])
        time.sleep(0.005)
    time.sleep(1)
    after = w.read()["anchors"]["chat-reply-bubble"]["rect"]
    whole = [rect for rect in seen if rect[2] == after[2] and rect[3] - rect[1] == after[3] - after[1]]
    return (whole[-1] if whole else None), after


def still(before, after):
    """Nothing moved but the last pixel of the bubble's own rise, which a short reply can finish inside."""
    return before is not None and all(abs(a - b) <= 64 for a, b in zip(before, after))


def main_chat(j, check, pair):
    b, w = j.backend, j.window
    b.stop()
    config = b.config()
    if "\nplugins:" not in config:
        (b.home / "config.yaml").write_text(config + "\nplugins:\n  enabled: [hermes-genui]\n", encoding="utf-8")
    boards = b.home / "plugin-data" / "hermes-genui" / "blocks"
    boards.mkdir(parents=True, exist_ok=True)
    (boards / "aaaa0009.json").write_text(json.dumps(BOARD), encoding="utf-8")
    b.start()
    colors = Path(os.environ["HOME"]) / ".local" / "share" / "wal-glass" / "palette.json"
    assert colors.is_relative_to(j.out), "the palette fixture stays inside the run's own home"
    colors.parent.mkdir(parents=True, exist_ok=True)
    colors.write_text(json.dumps(WALLPAPER), encoding="utf-8")
    w = j.restart()
    b.set_control("model.json", [
        {"when": "Is the harbour", "reply": "Yes, until six. The ferry leaves at **5:40**, so there is time for tea."},
        {"when": "Perfect", "reply": "Enjoy it."},
        {"when": "If the weather", "reply": "Will do."},
        {"when": "tide table", "reply": LONG},
        {"when": "harbour board", "reply": "Here is the harbour at a glance.\n\n::blocks{id=\"aaaa0009\"}\n\nThe wind drops after noon."},
        {"when": "are being held", "reply": "HELD-ANSWER the agents can wait."},
        {"when": "run the slow check", "calls": [["terminal", {"command": "sleep 3; echo slow-check-output", "background": True,
                                                                "notify": True}]], "reply": "Started it."},
        {"when": "slow-check-output", "reply": "CHECK-ANSWER the slow check passed."}])

    def words(frame=None):
        return " | ".join(text for _, text in (frame or w.read())["state"]["messages"])

    def holds(*parts, seconds=60):
        return pair.soft_wait(w, lambda f: not f["state"]["running"] and all(p in words(f) for p in parts), seconds) is not None

    def themes(name):
        """The chat in Light, Dark and a wallpaper's own colours over a painting."""
        for theme, backdrop in (("light", "plain"), ("walglass", "conclave"), ("dark", "plain")):
            pair.open_settings(w)
            w.click(f"backdrop-{backdrop}")
            w.click(f"appearance-{theme}")
            pair.wait(w, lambda f: f["state"]["shell"]["appearance"].lower() == theme, f"{theme} did not apply")
            pair.close_overlay(w)
            pair.shot(w, j.out, f"main-chat-{name}-{theme}", settle=1)

    w.click("noah-home")
    pair.wait(w, lambda f: f["state"]["home"] and f["state"]["session"], "the main agent did not open")
    pair.send(w, "Is the harbour cafe open today")
    film = record(j.out / "main-chat-entrance.ts", 9)
    time.sleep(2 if film else 0)
    before, after = finishing(w, pair, "Perfect, book a table for two", "Enjoy it.")
    check("finishing a reply moves nothing", still(before, after), (before, after))
    check("the answer arrived", holds("Enjoy it."), words())
    if film:
        film.wait(timeout=30)
        frames = distinct_frames(j.out / "main-chat-entrance.ts")
        check("the entrance moves on film", frames >= 10, frames)
    themes("short")
    frame = w.read()
    check("both sides are in bubbles", "chat-reply-bubble" in frame["anchors"], sorted(frame["anchors"]))

    pair.send(w, WORDY)
    themes("wordy")
    w.resize("broad")
    w.click("oracle-pane-toggle")
    pair.wait(w, lambda f: "oracle-pane" not in f["anchors"], "the side pane did not close")
    pair.shot(w, j.out, "main-chat-wordy-broad", settle=1)
    w.click("oracle-pane-toggle")
    w.resize("wide")
    pair.wait(w, lambda f: "oracle-pane" in f["anchors"], "the side pane did not come back")
    time.sleep(1)
    pair.send(w, "Write me a reader for the tide table")
    themes("long")
    pair.send(w, "Show me the harbour board")
    pair.wait(w, lambda f: any(v["resource"] == "aaaa0009" for v in f["state"]["nativePlugins"]), "the board did not draw")
    themes("board")

    before, seen = words(), []
    b.set_control("agent-notice.json", NOTICE)
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        seen.append(words())
        if b.chat_to("are being held") is not None:
            deadline = min(deadline, time.monotonic() + 6)
        time.sleep(0.05)
    check("the notice woke the main agent", b.chat_to("are being held") is not None)
    stored = stored_notices(b.home)
    check("the notice is stored as a machine row", stored == [("internal_notification",)], stored)
    check("the notice and its answer never showed, live", not any("being held" in s or "HELD-ANSWER" in s for s in seen),
          seen[-1])
    check("nothing else moved", words() == before, words())
    themes("held-notice")

    b.set_control("home-notes.json", REPORTS + ASKS)
    deadline = time.monotonic() + 60
    while stored_reports(b.home) < len(REPORTS + ASKS) and time.monotonic() < deadline:
        time.sleep(0.2)
    check("every report line is stored", stored_reports(b.home) == len(REPORTS + ASKS), stored_reports(b.home))
    pair.soft_wait(w, lambda f: "SHOWN-PROJECT" in words(f), 20)
    check("a question or a failure shows", all(part in words() for part in SHOWN), words())
    check("progress and finishes do not", "QUIET-" not in words(), words())
    pair.shot(w, j.out, "main-chat-reports-dark", settle=1)

    before, after = finishing(w, pair, "Please run the slow check", "Started it.")
    check("nor does finishing one that ran a tool", still(before, after), (before, after))
    check("the answer to a finished process shows", holds("CHECK-ANSWER"), words())
    check("its machine row does not", "slow-check-output" not in words(), words())
    pair.shot(w, j.out, "main-chat-process", settle=1)

    b.stop()
    b.start()
    w = j.restart()
    w.click("noah-home")
    check("after a restart the chat is the same", holds("Enjoy it.", "CHECK-ANSWER", *SHOWN)
          and not any(part in words() for part in ("QUIET-", "being held", "HELD-ANSWER", "slow-check-output")), words())
    pair.shot(w, j.out, "main-chat-reloaded", settle=1)

    os.environ["PANTHEON_REDUCE_MOTION"] = "1"
    try:
        w = j.restart()
    finally:
        del os.environ["PANTHEON_REDUCE_MOTION"]
    w.click("noah-home")
    check("the chat opens with less motion", holds("CHECK-ANSWER"), words())
    calm = j.out / "main-chat-reduced-motion.ts"
    film = record(calm, 9)
    time.sleep(2 if film else 0)
    before, after = finishing(w, pair, "Perfect, book a table for two", "Enjoy it.")
    check("with less motion a reply never moves", before == after, (before, after))
    if film:
        film.wait(timeout=30)
        frames = distinct_frames(calm)
        check("the fade is on film", frames >= 3, frames)
    w = j.restart()

    pair.new_chat(w)
    pair.send(w, "In this thread, run the slow check")
    check("another chat keeps its machine row", holds("CHECK-ANSWER") and "slow-check-output" in words(), words())
    check("and has no reply bubble", "chat-reply-bubble" not in w.read()["anchors"])
    pair.shot(w, j.out, "other-chat-keeps-rows", settle=1)
    b.set_control("model.json", {})


def subagent_bar(j, check, pair):
    """The main agent hands one task off: its bar counts the task while it runs, and leaves when it ends.

    An old question the gateway lists no task for sits in the chat throughout: it never counts, not even
    while the chat is being opened or read again."""
    b, w = j.backend, j.window
    b.set_control("model.json", [
        {"when": "A Home assignment update just arrived", "reply": "The pier is measured."},
        {"when": "PIER-BRIEF", "reply": "The pier is forty metres long and sound from end to end.", "delay": 15},
        {"when": "have the pier measured", "reply": "It is being measured.",
         "calls": [["home_dispatch", {"title": "Measure the pier", "brief": "PIER-BRIEF Measure the pier."}]]}])

    def label(frame):
        bar = frame["anchors"].get(f"subagent-bar/{frame['state']['activeKey']}")
        return bar and bar["text"]["label"]

    def labels(until, seconds):
        """Every label the bar had until *until(frame)* holds or time is up."""
        found, deadline = [], time.monotonic() + seconds
        while time.monotonic() < deadline:
            frame = w.read()
            if frame:
                found.append(label(frame))
                if until(frame):
                    break
            time.sleep(0.005)
        return found

    def roster():
        """The gateway's own list of the main agent's running tasks; None when it sends no list."""
        tasks = pair.gw("subagent.list", session_id=home).get("thralls")
        return None if tasks is None else [(task["title"], task["phase"]) for task in tasks]

    w.click("noah-home")
    home = pair.wait(w, lambda f: f["state"]["home"] and f["state"]["session"], "the main agent did not open")["state"]["session"]
    pair.wait(w, lambda f: not f["state"]["running"], "the main agent is still busy")
    b.set_control("home-notes.json", ASKS)
    seen = labels(lambda f: any("SHOWN-PROJECT" in words for _, words in f["state"]["messages"]), 30)
    seen += labels(lambda f: False, 3)
    # Coming back from a chat in use reads this one before the gateway's list of tasks: hold the list back to
    # see that gap.
    pair.new_chat(w)
    pair.send(w, "Is the tide in")
    slow = j.runner.private / "client-a" / "slow.json"
    slow.write_text('{"subagent.list": 1.5}')
    w.click("noah-home")
    seen += labels(lambda f: False, 4)
    slow.unlink()
    pair.wait(w, lambda f: f["state"]["home"] and f["state"]["session"] == home, "the main agent did not open again")
    check("no bar before a task starts", set(seen) == {None} and roster() == [], (set(seen), roster()))
    pair.send(w, "Please have the pier measured", reply=False)
    shown = pair.soft_wait(w, lambda f: label(f) is not None, 12)
    listed = roster()
    check("the gateway lists the running task", listed == [("Measure the pier", "started")], listed)
    check("the bar reads 1 Active Subagent while it runs", shown is not None and label(shown) == "1 Active Subagent",
          (shown and label(shown), listed))
    pair.shot(w, j.out, "subagent-bar-running", settle=1)
    seen, deadline = [], time.monotonic() + 60
    while roster() and time.monotonic() < deadline:
        frame = w.read()
        if roster():  # still running after the frame was read
            seen.append(label(frame))
    check("it stays until the task ends", bool(seen) and set(seen) == {"1 Active Subagent"}, seen)
    check("the gateway drops the finished task", roster() == [], roster())
    gone = pair.soft_wait(w, lambda f: label(f) is None and f["state"]["activityStack"]["allSubagents"] == 0, 20)
    check("the bar is gone after it finishes", gone is not None, label(w.read()))
    seen = labels(lambda f: not f["state"]["running"]
                  and ["assistant", "The pier is measured."] in f["state"]["messages"], 40)
    seen += labels(lambda f: False, 3)
    told = w.read()["state"]["messages"]
    check("the main agent tells the outcome", ["assistant", "The pier is measured."] in told, told[-4:])
    check("no bar comes back with it", set(seen) == {None}, set(seen))
    text = " | ".join(words for _, words in w.read()["state"]["messages"])
    check("its start and finish lines stay hidden", "Task started" not in text and "Task completed" not in text, text)
    pair.shot(w, j.out, "subagent-bar-gone", settle=1)
    b.set_control("model.json", {})
