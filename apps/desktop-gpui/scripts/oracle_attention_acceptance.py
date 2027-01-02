"""Oracle attention journey (`PARITY_ORACLE_ATTENTION_ONLY=1`), synthetic only.

Real XTest pointer and keys against `oracle_attention_fixture.py`: Oracle opens as its conversation
with the attention panel on the right, grouped Needs You / In Progress / Done and by project
(Gimme, Finances, No project). The journey drags the divider both ways, folds and opens a group and
a project, watches a running row's live line change, approves an approval, picks a question's
choice, sees a refused action roll back with its sentence, opens the finished work's file through
Review (the chat in the pane, its artifacts beside it), marks it done, merges a ready pull request
after its confirmation (and finds no Merge on the red one), dismisses a finished row and then all,
walks the rows by keyboard, sees a new ask arrive, the hidden pane's dot, a failed refresh, the calm
empty state, 200 rows, and the narrow window. It ends over several open chats (more than the tile
limit): Oracle covers them, hands them back as they were, and opens any row's chat over the panel,
a project's too, with Oracle still answering beside it; closing it shows the list where it was, and a
row with no chat is only selected. Screenshots at 1024×720 and 1600×1100 in dark and light.
"""
import json
import subprocess
import time
from itertools import pairwise

from frame_capture import CaptureError
from parity_driver import Unavailable, apply_rect, require
from slow_answers import double_click, hold, release, sent, stays

HOME = "fixture-shared-home"
LARGE = [1600, 1100]


def oracle(frame):
    return frame["state"]["oracle"]


def feed(frame):
    return oracle(frame)["panel"]


def rect(frame, name):
    return apply_rect(frame["anchors"][name])


def group(frame, key):
    return next((item for item in feed(frame)["groups"] if item["key"] == key), None)


def rows(frame, key=None):
    """Every shown row, in order (one group's when `key` is given)."""
    return [row for item in feed(frame)["groups"] if key in (None, item["key"])
            for project in item["projects"] for row in project["rows"]]


def where(frame, row_key):
    for item in feed(frame)["groups"]:
        for project in item["projects"]:
            for row in project["rows"]:
                if row["key"] == row_key:
                    return item["key"], project["name"], row
    return None, None, None


def flag(log, name):
    log.with_name(name).touch()


def rest_pointer(window):
    """Park the pointer where no hover or tooltip shows: the conversation's margin, else the corner."""
    frame = window.read()
    if "oracle-stage" in frame["anchors"]:
        left, top, _, _ = rect(frame, "oracle-stage")
        window.ids.move_in_client(window.window, round(left + 6), round(top + 60))
    else:
        window.ids.move_in_client(window.window, 2, 2)


def shot(window, out, name, settle=0.4):
    rest_pointer(window)
    time.sleep(settle)
    window.png(out / f"{name}.png")
    (out / f"{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


def panel_shown(frame):
    state = oracle(frame)
    return (state["view"] and feed(frame)["supported"] and feed(frame)["loaded"] and state["paneProgress"] == 1
            and state["thread"] is None and state["threadProgress"] == 0 and "attention-panel" in frame["anchors"]
            and "oracle-stage" in frame["anchors"])


def back_on_oracle(frame):
    return panel_shown(frame) and frame["state"]["session"] == HOME and frame["state"]["home"]


def thread_open(frame, session):
    state = oracle(frame)
    return ((state["thread"] or {}).get("session") == session and state["threadProgress"] == 1
            and "oracle-thread" in frame["anchors"] and frame["state"]["session"] == session)


def board(frame):
    return frame["state"]["board"]


def reveal(window, name):
    """Wheel the panel's list until `name` sits fully inside the panel."""
    for _ in range(40):
        frame = window.wait(lambda f: "attention-panel" in f["anchors"] and name in f["anchors"],
                            f"{name} is not in the panel")
        _, view_top, _, view_bottom = rect(frame, "attention-panel")
        left, top, right, bottom = rect(frame, name)
        if top >= view_top - 1 and bottom <= view_bottom + 1:
            return
        window.ids.move_in_client(window.window, round((left + right) / 2), round((view_top + view_bottom) / 2))
        wheel = 5 if bottom > view_bottom else 4  # X11 wheel: 5 scrolls down, 4 up
        window.ids.button(True, wheel)
        window.ids.button(False, wheel)
        time.sleep(0.12)
    raise Unavailable(f"{name} never scrolled into the panel")


def tap(window, name):
    reveal(window, name)
    window.click(name)


def focus_panel(window):
    """A click in the panel gives it the keys (a group header, folded and opened again)."""
    # Each header's click flips the state it was painted in, so the second waits for the first.
    folded = group(window.read(), "needs_you")["collapsed"]
    tap(window, "attention-group:needs_you")
    window.wait(lambda f: group(f, "needs_you")["collapsed"] != folded, "a click on the group header did not fold it")
    tap(window, "attention-group:needs_you")
    window.wait(lambda f: feed(f)["focused"] and not group(f, "needs_you")["collapsed"],
                "a click in the panel did not give it the keys")


def size(window, viewport):
    window.viewport = viewport
    window.ids.resize(window.window, *viewport)
    window.wait(lambda frame: frame["viewport"] == viewport, f"client viewport did not resize to {viewport}")


def open_oracle(window, out):
    window.resize("wide")
    window.state(boot="ready", overlay=None)
    if not window.read()["state"]["home"]:
        window.click("noah-home")
    frame = window.wait(lambda f: back_on_oracle(f) and len(rows(f)) >= 12,
                        "Oracle did not open with its attention panel beside it")
    state = oracle(frame)
    require(state["beside"] and state["paneOpen"], f"the panel is not beside Oracle: {state}")
    stage, pane = rect(frame, "oracle-stage"), rect(frame, "oracle-pane")
    require(stage[2] <= pane[0] + 1, f"the conversation is not left of the panel: {stage} {pane}")
    labels = [item["label"] for item in feed(frame)["groups"]]
    require(labels == ["Needs You", "In Progress", "Done"], f"group order: {labels}")
    needs = group(frame, "needs_you")
    require([project["name"] for project in needs["projects"]] == ["Finances", "Gimme", "No project"],
            f"Needs You is not split by project: {needs['projects']}")
    require(needs["count"] == 6 and feed(frame)["needsYou"] == 6, f"Needs You counts {needs['count']}")
    # Each ask carries its own answer.
    for name in ("attention-choice:att-cache:once", "attention-choice:att-cache:session",
                 "attention-choice:att-cache:always", "attention-choice:att-cache:deny",
                 "attention-choice:att-offsite:friday", "attention-choice:att-offsite:saturday",
                 "attention-merge:att-export", "attention-checks:att-export", "attention-review:att-export",
                 "attention-checks:att-login", "attention-review:att-login",
                 "attention-done:att-q3", "attention-review:att-q3", "attention-answer:att-photos",
                 "attention-group:needs_you", "attention-group:running", "attention-group:done",
                 "attention-project:needs_you:p_gimme", "attention-project:needs_you:",
                 "attention-dismiss:att-standup", "attention-dismiss-all"):
        require(name in frame["anchors"], f"{name} did not paint")
    # Yes and no lead an approval; the wider permissions come after them.
    order = [rect(frame, f"attention-choice:att-cache:{choice}") for choice in ("once", "deny", "session", "always")]
    require(all((a[1], a[0]) < (b[1], b[0]) for a, b in pairwise(order)), f"the approval's order: {order}")
    # A red pull request can be reviewed, never merged from here.
    require("attention-merge:att-login" not in frame["anchors"], "a pull request with failing checks offers Merge")
    _, _, login = where(frame, "att-login")
    require(login["checks"] == "failing", f"the red PR's checks: {login}")
    _, _, export = where(frame, "att-export")
    require(export["checks"] == "passing" and export["line"] == "PR #41 is ready to merge", f"the ready PR: {export}")
    # Running rows say what they do now; long names stay on one line inside the panel.
    _, _, settings = where(frame, "att-settings")
    require(settings["line"] == "Reading settings.rs" and settings["elapsed"].endswith("m"), f"running row: {settings}")
    long, short = rect(frame, "attention-row:att-export-long"), rect(frame, "attention-row:att-newsletter")
    require(long[2] <= pane[2] + 1 and abs((long[3] - long[1]) - (short[3] - short[1])) <= 1,
            f"a long name breaks its row: {long} against {short}")
    require("oracle-pane-toggle" in frame["anchors"] and "oracle-pane-dot" not in frame["anchors"],
            "the open panel's toggle is missing or carries a dot")


def at_size(window, name):
    """Resize (a contract view or an exact size), wait for Oracle laid out at the new width, and show
    the panel: beside the conversation when there is room, slid over it when narrow."""
    before = oracle(window.read())["width"]
    if isinstance(name, list):
        size(window, name)
    else:
        window.resize(name)
    frame = window.wait(lambda f: oracle(f)["view"] and oracle(f)["width"] != before and oracle(f)["width"] > 0
                        and not f["state"].get("motion", {}).get("panes"), f"Oracle did not lay out at {name}")
    if oracle(frame)["paneProgress"] == 0:
        window.click("oracle-pane-toggle")
    return window.wait(lambda f: oracle(f)["paneProgress"] == 1 and "attention-panel" in f["anchors"],
                       f"the panel did not show at {name}")


def hide_slide_over(window):
    if not oracle(window.read())["beside"]:
        window.click("oracle-pane-toggle")
        window.wait(lambda f: oracle(f)["paneProgress"] == 0, "the narrow panel did not slide away")


def check_looks(window, out):
    """The panel at the smallest and the largest window, in dark and light."""
    from shell_acceptance import set_appearance
    for look in ("dark", "light"):
        if look == "light":
            set_appearance(window, "Light", False)
        for name, viewport in (("narrow", "narrow"), ("large", LARGE), ("wide", "wide")):
            at_size(window, viewport)
            if name != "wide":
                shot(window, out, f"attention-{name}-{look}")
            hide_slide_over(window)
    set_appearance(window, "Dark", False)
    window.wait(back_on_oracle, "Oracle did not come back wide")
    shot(window, out, "attention-wide-dark")


def check_divider(window, out):
    from project_manager_acceptance import check_divider as drag
    drag(window, "oracle-divider", "oracle-stage", "oracle-pane", oracle, log=out / "attention-divider.json")
    window.wait(back_on_oracle, "the divider left Oracle's view")


def check_folds(window):
    tap(window, "attention-group:running")
    frame = window.wait(lambda f: group(f, "running")["collapsed"] and "attention-row:att-settings" not in f["anchors"],
                        "In Progress did not fold")
    require(group(frame, "running")["count"] == 4, "a folded group lost its count")
    tap(window, "attention-group:running")
    window.wait(lambda f: not group(f, "running")["collapsed"] and "attention-row:att-settings" in f["anchors"],
                "In Progress did not open again")
    tap(window, "attention-project:done:p_fin")
    window.wait(lambda f: "attention-row:att-reconcile" not in f["anchors"]
                and "attention-row:att-standup" in f["anchors"], "a project inside Done did not fold")
    tap(window, "attention-project:done:p_fin")
    window.wait(lambda f: "attention-row:att-reconcile" in f["anchors"], "the project did not open again")


def check_live(window, log):
    flag(log, "attention-latest")
    window.wait(lambda f: where(f, "att-settings")[2]["line"] == "Running tests",
                "the running row's live line did not update")


def check_progress(window, out, log):
    """A working line draws a bar or segments only for work that can be measured, and always says it is alive."""
    flag(log, "attention-progress")
    window.wait(lambda f: all(f"progress-detail:{key}" in f["anchors"] for key in
                              ("att-settings", "att-newsletter", "pm-p_gimme", "att-export-long")),
                "the running rows do not show their progress")
    reveal(window, "attention-row:att-export-long")
    shot(window, out, "attention-progress")
    anchors = window.read()["anchors"]
    for key, drawn in (("att-settings", True), ("att-newsletter", True), ("pm-p_gimme", False),
                       ("att-export-long", False)):
        require((f"progress-gauge:{key}" in anchors) == drawn, f"{key} has the wrong bar")


def check_answers(window, out, log):
    tap(window, "attention-choice:att-cache:once")
    frame = window.wait(lambda f: where(f, "att-cache")[0] == "running", "Approve did not move the row at once")
    window.wait(lambda f: where(f, "att-cache")[2]["line"] == "Running rm -rf build/cache"
                and not where(f, "att-cache")[2]["pending"], "the approval did not land")
    # A second click on a row already answered changes nothing (the button is gone).
    require("attention-choice:att-cache:once" not in window.read()["anchors"], "the answered approval kept its buttons")
    tap(window, "attention-choice:att-offsite:friday")
    window.wait(lambda f: where(f, "att-offsite")[2] and where(f, "att-offsite")[2]["line"] == "Booking Friday",
                "picking a choice did not answer the question")
    # A refusal rolls the row back and says why.
    flag(log, "attention-refuse")
    tap(window, "attention-done:att-q3")
    frame = window.wait(lambda f: where(f, "att-q3")[0] == "needs_you" and where(f, "att-q3")[2]["refused"]
                        and "attention-refused:att-q3" in f["anchors"], "a refused action did not roll back")
    require("changed since you saw it" in where(frame, "att-q3")[2]["refused"], "the refusal is not a sentence")
    shot(window, out, "attention-refused")


def check_slow_ask(window, out, log):
    """An agent's own ask, answered in Oracle's chat with the gateway seconds behind."""
    flag(log, "attention-person-ask")
    window.wait(lambda f: "ask-choice/Blue" in f["anchors"], "the agent's ask has no card")
    before = sent(log)
    hold(log)
    double_click(window, "ask-choice/Blue")
    window.wait(lambda f: "ask-card" not in f["anchors"] and "ask-answered" in f["anchors"]
                and where(f, "att-person")[0] == "running", "the answered ask waited for the gateway")
    shot(window, out, "ask-answered", 0)
    reads = feed(window.read())["reads"]
    flag(log, "attention-change")  # the feed still asks
    window.wait(lambda f: feed(f)["reads"] > reads, "the list was not read again")
    stays(window, lambda f: "ask-card" not in f["anchors"], "a feed from before the answer brought the ask back")
    require(sent(log) == before + 1, f"a double click sent {sent(log) - before} answers")
    release(log, lost=True)
    window.wait(lambda f: "ask-card" in f["anchors"] and "ask-retry" in f["anchors"], "a lost answer did not bring the ask back")
    shot(window, out, "ask-lost")
    window.click("ask-retry")
    window.wait(lambda f: where(f, "att-person")[2]["line"] == "Booking Blue" and "ask-card" not in f["anchors"],
                "the retry did not land")
    require(sent(log) == before + 2, "the retry did not go out once")
    flag(log, "attention-person-gone")
    window.wait(lambda f: where(f, "att-person")[0] is None, "the ask's row stayed")


def check_review(window, out):
    tap(window, "attention-review:att-q3")
    frame = window.wait(lambda f: thread_open(f, "att-q3") and "file-viewer" in f["anchors"]
                        and (f["state"]["files"]["selected"] or "").endswith("q3-summary.md"),
                        "Review did not open the chat with q3-summary.md in the viewer")
    require(feed(frame)["reviewed"] == "/synthetic/finances/reports/q3-summary.md", f"Review opened {feed(frame)['reviewed']}")
    shot(window, out, "attention-review")
    window.click("file-viewer-close")
    window.wait(lambda f: "file-viewer" not in f["anchors"], "the viewer did not close")
    window.click("oracle-thread-back")
    window.wait(back_on_oracle, "Back did not return to the panel")
    tap(window, "attention-done:att-q3")
    window.wait(lambda f: where(f, "att-q3")[0] == "done", "Mark done did not move the row to Done")


def check_merge(window, out):
    tap(window, "attention-merge:att-export")
    window.wait(lambda f: feed(f)["confirmMerge"] == "att-export"
                and "attention-merge-confirm:att-export" in f["anchors"], "Merge did not ask first")
    shot(window, out, "attention-merge-confirm")
    tap(window, "attention-merge-confirm:att-export")
    window.wait(lambda f: where(f, "att-export")[0] == "done"
                and "Merged PR #41" in where(f, "att-export")[2]["line"], "the merge did not land in Done")


def check_dismiss(window, out):
    tap(window, "attention-dismiss:att-standup")
    window.wait(lambda f: where(f, "att-standup")[0] is None, "Dismiss did not clear the row")
    shot(window, out, "attention-after-actions")
    tap(window, "attention-dismiss-all")
    window.wait(lambda f: group(f, "done")["count"] == 0 and "attention-group:done" not in f["anchors"],
                "Dismiss all did not clear Done")


def check_keys_reach_panel(window):
    """Ctrl+Alt+Right takes the keys from Oracle's composer to the panel's first row, bringing a
    hidden panel back; Ctrl+Alt+Left returns them."""
    window.click("draft")
    window.wait(lambda f: f["state"]["draftFocused"], "Oracle's composer did not take the keys")
    window.click("oracle-pane-toggle")
    window.wait(lambda f: oracle(f)["paneProgress"] == 0, "the panel did not hide")
    window.ids.key("Right", "Control_L", "Alt_L")
    window.wait(lambda f: back_on_oracle(f) and feed(f)["focused"] and feed(f)["selected"] is not None,
                "Ctrl+Alt+Right did not give the panel the keys")
    window.ids.key("Left", "Control_L", "Alt_L")
    window.wait(lambda f: not feed(f)["focused"] and f["state"]["draftFocused"],
                "Ctrl+Alt+Left did not give Oracle's composer the keys back")


def check_keyboard(window):
    check_keys_reach_panel(window)
    focus_panel(window)
    window.ids.key("Down")
    frame = window.wait(lambda f: feed(f)["selected"] is not None, "Down did not select a row")
    first = feed(frame)["selected"]
    window.ids.key("Down")
    frame = window.wait(lambda f: feed(f)["selected"] not in (None, first), "Down did not move to the next row")
    window.ids.key("Up")
    window.wait(lambda f: feed(f)["selected"] == first, "Up did not move back")
    _, _, row = where(window.read(), first)
    window.ids.key("Return")
    window.wait(lambda f: thread_open(f, row["key"]) and not board(f)["open"],
                f"Enter did not open the selected row over the panel: {row}")
    window.ids.key("Escape")
    window.wait(back_on_oracle, "Escape did not return to the panel")
    focus_panel(window)
    window.ids.key("Escape")
    window.wait(lambda f: not feed(f)["focused"] and f["state"]["draftFocused"],
                "Escape did not return the keys to Oracle's composer")


def check_arrivals(window, out, log):
    flag(log, "attention-new")
    window.wait(lambda f: where(f, "att-budget")[0] == "needs_you" and where(f, "att-deploy")[0] == "needs_you"
                and "attention-choice:att-budget:-500" in f["anchors"], "a new question did not arrive")
    window.click("oracle-pane-toggle")
    frame = window.wait(lambda f: oracle(f)["paneProgress"] == 0 and "oracle-pane-dot" in f["anchors"],
                        "the hidden panel has no dot while something needs you")
    require(oracle(frame)["dot"], "the probe reports no dot")
    shot(window, out, "attention-hidden-dot")
    window.click("oracle-pane-toggle")
    window.wait(back_on_oracle, "the panel did not come back")


def check_states(window, out, log):
    failing = log.with_name("attention-fail")
    failing.touch()
    window.wait(lambda f: feed(f)["error"] and feed(f)["loaded"] and "attention-stale" in f["anchors"],
                "a failed refresh did not keep the list and say so")
    shot(window, out, "attention-stale")
    # A change is pushed every second and every read fails: the reads wait 1, 2, 4, then 8 seconds.
    time.sleep(12)
    reads = json.loads(log.with_name("attention-failed-reads.json").read_text(encoding="utf-8"))
    print("oracle-attention: failed reads at", [round(at - reads[0], 1) for at in reads], flush=True)
    require(3 <= len(reads) <= 5, f"{len(reads)} failed reads in 12 s: the panel did not back off")
    failing.unlink()
    tap(window, "attention-refresh")
    window.wait(lambda f: not feed(f)["error"] and "attention-stale" not in f["anchors"], "Try again did not read")
    empty = log.with_name("attention-empty")
    empty.touch()
    flag(log, "attention-change")
    try:
        window.wait(lambda f: "attention-empty" in f["anchors"] and feed(f)["needsYou"] == 0,
                    "nothing to show is not the calm empty state")
        shot(window, out, "attention-empty-dark")
    finally:
        empty.unlink(missing_ok=True)
    flag(log, "attention-change")
    window.wait(lambda f: where(f, "att-budget")[0] == "needs_you", "the list did not come back")


def check_hostile(window, out, log):
    """A double-clicked Approve answers once; an answer sent after the chat already answered says so."""
    reveal(window, "attention-choice:att-deploy:once")
    left, top, right, bottom = rect(window.read(), "attention-choice:att-deploy:once")
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(2):
        window.ids.button(True)
        window.ids.button(False)
    window.wait(lambda f: where(f, "att-deploy")[0] == "running" and not where(f, "att-deploy")[2]["pending"],
                "the double-clicked approval did not land")
    time.sleep(0.5)
    answers = json.loads(log.with_name("attention-answers.json").read_text(encoding="utf-8"))
    require([answer for answer in answers if answer[0] == "att-deploy"] == [["att-deploy", "once"]],
            f"a double click answered more than once: {answers}")
    elsewhere = log.with_name("attention-elsewhere")
    elsewhere.touch()
    window.wait(lambda f: not elsewhere.exists(), "the fixture did not answer in the chat")
    tap(window, "attention-choice:att-budget:-500")
    window.wait(lambda f: where(f, "att-budget")[0] == "running"
                and (where(f, "att-budget")[2]["refused"] or "").startswith("Already answered elsewhere"),
                "an answer after the chat answered did not say so")
    shot(window, out, "attention-answered-elsewhere")


def check_handoff(window, out, log):
    """A handoff and its updates add words, never a card; the session link opens the thread."""
    flag(log, "attention-card")
    window.wait(lambda f: ["assistant", "Gotcha, sent this to Gimme."] in f["state"]["messages"], "the handoff was not said")
    flag(log, "attention-card-asks")
    frame = window.wait(lambda f: "session-link/att-settings" in f["anchors"], "Oracle's words do not link the thread")
    # The chat the message is about: its title on one line in the gap above, and it opens the chat.
    frame = window.wait(lambda f: f if (f["anchors"].get("chat-line/att-settings", {}).get("text") or {}).get("text")
                        == "Polish the settings page" else None, "the message does not name its chat")
    line = frame["anchors"]["chat-line/att-settings"]["rect"]
    link = frame["anchors"]["session-link/att-settings"]["rect"]
    require(line[3] <= link[1] + 64, f"the chat line covers its message: {line} {link}")
    shot(window, out, "oracle-handoff-words")
    cards = [name for name in frame["anchors"] if name.startswith(("oracle-card", "task-notice"))]
    require(not cards, f"a thread card painted in Oracle's chat: {cards}")
    for name in ("session-link/att-settings", "chat-line/att-settings"):
        window.wait(lambda f: name in f["anchors"], f"{name} is not painted")
        window.click(name)
        window.wait(lambda f: f["state"]["session"] == "att-settings" and not f["state"]["home"],
                    f"{name} did not open its thread")
        window.click("noah-home")
        window.wait(back_on_oracle, "the sidebar did not return to Oracle")


def check_many(window, out, log):
    flag(log, "attention-many")
    frame = window.wait(lambda f: group(f, "running")["count"] >= 200, "200 working rows did not arrive")
    started = time.monotonic()
    flag(log, "attention-latest")
    window.wait(lambda f: group(f, "running")["count"] >= 200, "the long list stopped painting")
    require(time.monotonic() - started < 5, "the long list is slow to repaint")
    shot(window, out, "attention-many")
    # The keyboard walks into the long list and keeps the row in view.
    focus_panel(window)
    for _ in range(30):
        window.ids.key("Down")
    frame = window.wait(lambda f: (f["anchors"].get(f"attention-row:{feed(f)['selected']}") is not None),
                        "the selected row is not painted")
    row = rect(frame, f"attention-row:{feed(frame)['selected']}")
    pane = rect(frame, "attention-panel")
    require(pane[1] - 1 <= row[1] and row[3] <= pane[3] + 1, f"the selected row is out of view: {row} {pane}")


def check_narrow(window, out):
    window.resize("narrow")
    frame = window.wait(lambda f: oracle(f)["view"] and "oracle-stage" in f["anchors"]
                        and (oracle(f)["beside"] or oracle(f)["paneProgress"] == 0),
                        "the narrow view did not keep the conversation")
    if not oracle(frame)["beside"]:
        window.wait(lambda f: "oracle-pane-dot" in f["anchors"], "the narrow conversation has no dot")
        shot(window, out, "attention-narrow-toggle")
        window.click("oracle-pane-toggle")
        frame = window.wait(lambda f: oracle(f)["paneProgress"] == 1 and "attention-panel" in f["anchors"],
                            "the panel did not slide over the narrow conversation")
        window.click("oracle-pane-toggle")
        window.wait(lambda f: oracle(f)["paneProgress"] == 0, "the narrow panel did not slide away")
    window.resize("wide")
    window.wait(lambda f: oracle(f)["beside"] and oracle(f)["paneProgress"] == 1, "the wide split did not return")


# --- over several open chats --------------------------------------------------------------------
OVER = ["att-newsletter", "att-photos", "att-offsite", "att-export-long", "att-settings", "att-cache",
        "att-login", "att-reconcile", "att-standup"]  # one more than Oracle's old limit of eight tiles


def tiles(frame):
    return [tile["sid"] for tile in frame["state"]["pantheon"]["tiles"] if tile["sid"] not in (None, HOME)]


def open_chats(window, chats):
    """Open each chat from the sidebar's search, beside the ones already open;
    the last one is left in front."""
    for sid in chats:
        if sid in tiles(window.read()) and sid != chats[-1]:
            continue
        window.click("sidebar-search")
        window.ids.type_ascii(sid)
        window.wait(lambda f: "group-Results" in f["anchors"] and f"stored:{sid}" in f["anchors"],
                    f"search did not find {sid}")
        window.click(f"stored:{sid}", from_edge=(18, 18))
        window.wait(lambda f: f["state"]["session"] == sid, f"{sid} did not open")
        window.click("sidebar-search")
        window.ids.key("Escape")
        window.wait(lambda f: "group-Results" not in f["anchors"], "the search did not clear")
    return window.wait(lambda f: set(chats) <= set(tiles(f)), "the chats are not all open")


def check_opens_over_chats(window, out):
    """Oracle opens however many chats are open, and covers them all."""
    open_chats(window, OVER)
    shot(window, out, "chats-before-oracle")
    window.click("noah-home")
    time.sleep(0.6)
    shot(window, out, "oracle-over-chats")
    frame = window.wait(back_on_oracle, "Oracle did not cover the open chats")
    require(set(OVER) <= set(tiles(frame)), f"opening Oracle closed chats: {tiles(frame)}")
    painted = [name for name in frame["anchors"] if name.startswith("session-pane/")]
    require(not painted, f"chats still paint beside Oracle: {painted}")


def check_keeps_chats(window, out):
    """Closing Oracle uncovers the same chats in the same places, on the one it was opened from."""
    open_chats(window, OVER[:3])
    before = window.read()
    window.click("noah-home")
    window.wait(back_on_oracle, "Oracle did not cover the open chats")
    window.ids.key("w", "Control_L")
    frame = window.wait(lambda f: not f["state"]["home"] and not oracle(f)["view"], "Oracle did not close")
    time.sleep(0.4)
    frame = window.read()
    require(tiles(frame) == tiles(before), f"the open chats changed: {tiles(before)} -> {tiles(frame)}")
    require(frame["state"]["session"] == before["state"]["session"], "another chat became the active one")
    places = {name: rect(before, name) for name in before["anchors"] if name.startswith("session-pane/")}
    require(places and places == {name: rect(frame, name) for name in places if name in frame["anchors"]},
            "the chats came back somewhere else")


def home_tab(frame):
    return next(tab for tab in frame["state"]["navigationTabs"] if tab["session"] == HOME)


def click_composer(window, name, up=110):
    """Click the text box of the chat a region holds: `up` pixels over its bottom middle, above the
    composer's row of buttons."""
    left, _, right, bottom = rect(window.read(), name)
    window.ids.move_in_client(window.window, round((left + right) / 2), round(bottom - up))
    window.ids.button(True)
    window.ids.button(False)


def check_project_row(window, out):
    """A project's row opens its chat over the panel, Oracle usable beside it, and closing it shows
    the list where it was."""
    open_chats(window, OVER[:3])
    window.click("noah-home")
    window.wait(back_on_oracle, "Oracle did not cover the open chats")
    row = "attention-row:att-reconcile"
    reveal(window, row)
    before = window.read()
    require(rect(before, "attention-group:needs_you")[1] < rect(before, "attention-panel")[1],
            "the list is not scrolled, so this proves nothing about its place")
    window.click(row)
    frame = window.wait(lambda f: board(f)["open"] or thread_open(f, "att-reconcile"), "the row opened nothing")
    require(not board(frame)["open"], "a project's row left Oracle for the project view")
    stage, thread = rect(frame, "oracle-stage"), rect(frame, "oracle-thread")
    require(stage == rect(before, "oracle-stage") and thread[0] >= stage[2] - 1,
            f"the chat is not beside Oracle: {stage} {thread}")
    require(oracle(frame)["stageKey"] == oracle(frame)["homeKey"], "Oracle left the stage")
    require(oracle(frame)["thread"]["context"] == "Finances", "the thread does not name its project")
    shot(window, out, "oracle-row-over-list")
    # Oracle still takes a message, and the thread stays open beside it.
    said = home_tab(window.read())["messages"]
    click_composer(window, "oracle-stage")
    window.ids.type_ascii("still here")
    window.wait(lambda f: home_tab(f)["draft"] == "still here", "Oracle's composer did not take the keys")
    window.ids.key("Return")
    window.wait(lambda f: home_tab(f)["messages"] > said and not home_tab(f)["draft"], "Oracle did not take the message")
    frame = window.read()
    require((oracle(frame)["thread"] or {}).get("session") == "att-reconcile" and "oracle-thread" in frame["anchors"],
            "writing to Oracle closed the thread")
    # And the keys go back to the thread with a click in it.
    click_composer(window, "oracle-thread")
    window.wait(lambda f: thread_open(f, "att-reconcile"), "a click in the thread did not give it the keys")
    window.click("oracle-thread-back")
    frame = window.wait(back_on_oracle, "Back did not return to the panel")
    require(rect(frame, row) == rect(before, row), "the list did not come back where it was")


def check_row_without_chat(window, out):
    """A finished task that never had a chat: a click selects it and goes nowhere."""
    tap(window, "attention-row:card:att-paper")
    window.wait(lambda f: board(f)["open"] or feed(f)["selected"] == "card:att-paper", "the row was not selected")
    time.sleep(0.4)
    frame = window.read()
    require(back_on_oracle(frame) and not board(frame)["open"], "a row with no chat went somewhere")


def check_loose_row(window, out):
    """A row without a project opens its own chat, in Oracle's pane."""
    open_chats(window, OVER[:3])
    window.click("noah-home")
    window.wait(back_on_oracle, "Oracle did not cover the open chats")
    tap(window, "attention-row:att-photos")
    frame = window.wait(lambda f: thread_open(f, "att-photos"), "the row did not open its chat")
    require(not board(frame)["open"], "a row without a project opened one")
    window.click("oracle-thread-back")
    frame = window.wait(back_on_oracle, "Back did not return to the panel")
    require("att-photos" in tiles(frame), "reading a chat in Oracle's pane closed its tile")


OVER_CHATS = (check_opens_over_chats, check_keeps_chats, check_project_row, check_row_without_chat, check_loose_row)


class Diagnosed:
    """A failed wait leaves the frame it stopped on: a screenshot and what Oracle reported."""

    def __init__(self, window, out):
        self.window, self.out = window, out
        self.inner = window.wait

    def __call__(self, condition, reason):
        try:
            return self.inner(condition, reason)
        except (Unavailable, KeyError, TypeError):
            frame = self.window.read() or {}
            state = frame.get("state") or {}
            print("oracle-attention: last attention state:",
                  json.dumps((state.get("oracle") or {}).get("panel"))[:4000], flush=True)
            print("oracle-attention: session", state.get("session"), "anchors",
                  sorted(name for name in (frame.get("anchors") or {}) if "attention" in name or "oracle" in name),
                  flush=True)
            try:
                self.window.png(self.out / "attention-failed.png")
                (self.out / "attention-failed.json").write_text(json.dumps(frame), encoding="utf-8")
            except (CaptureError, Unavailable, OSError, subprocess.SubprocessError) as error:
                print("oracle-attention: no failure capture:", error, flush=True)
            raise


def journey(window, out, log):
    window.wait = Diagnosed(window, out)
    open_oracle(window, out)
    check_looks(window, out)
    check_divider(window, out)
    check_folds(window)
    for check in OVER_CHATS:
        check(window, out)
    check_live(window, log)
    check_progress(window, out, log)
    check_answers(window, out, log)
    check_slow_ask(window, out, log)
    check_review(window, out)
    check_merge(window, out)
    check_dismiss(window, out)
    check_keyboard(window)
    check_arrivals(window, out, log)
    check_states(window, out, log)
    check_hostile(window, out, log)
    check_handoff(window, out, log)
    check_many(window, out, log)
    check_narrow(window, out)
    window.png(out / "shell-quota-refreshed.png")
    print("Oracle attention journey passed", flush=True)
