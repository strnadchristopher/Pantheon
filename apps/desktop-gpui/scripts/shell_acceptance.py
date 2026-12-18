#!/usr/bin/env python3
"""Synthetic acceptance for the installed-shape native shell.

Launches a normal build exactly as installed (no `--portal-assets`) against the
synthetic fixture on a private display, with dozens of synthetic stored chats
and the synthetic quota plugin, at 1280x860 and at the 1024px docking floor.
Checks: session rows keep 40px and never overlap, the list scrolls and pages,
rail/sidebar icons paint, no usage-stats offer appears anywhere, quota status
chips render and open the pane, and only the explicit Refresh contacts
providers. No user home, installed plugin, network or model request is used.
"""
import argparse
from itertools import pairwise
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from types import SimpleNamespace

from parity_driver import USAGE_OFFER_ANCHORS, X11, Window, apply_rect, require

VIEWPORTS = {"wide": [1280, 860], "narrow": [1024, 720]}
SESSION_ROWS = 96  # > one 80-row page, so Load more is exercised
ROW_HEIGHT = 40
ICON_ANCHORS = ("rail-chat", "nav-agents", "nav-connections", "nav-capabilities", "nav-library",
                "nav-routines", "rail-updates", "rail-notifications", "rail-settings")
# The MVP shell hides the rail; its icons live in the sidebar.
MVP_ICON_ANCHORS = ("sidebar-settings", "sidebar-update", "layout-grid", "layout-master",
                    "layout-dwindle", "layout-columns", "flip")
QUOTA_CHIPS = ("plugin-control/quota-status/anthropic", "plugin-control/quota-status/openai-codex")


def viewports():
    if os.environ.get("PARITY_PROCESS_SPILL"):
        return {**VIEWPORTS, "wide": [1600, 1160]}
    return VIEWPORTS


def rows(frame):
    return {name: apply_rect(anchor) for name, anchor in frame["anchors"].items()
            if name.startswith("stored:synthetic-")}


def check_rows(frame, view):
    found = rows(frame)
    require(len(found) >= 20, f"{view}: only {len(found)} synthetic rows painted")
    sidebar_left, _, sidebar_right, _ = apply_rect(frame["anchors"]["sidebar"])
    ordered = sorted(found.items(), key=lambda item: item[1][1])
    for name, (left, top, right, bottom) in ordered:
        # The absolute probe is inside the button's two 1px borders.
        outer_height = bottom - top + 2
        require(abs(outer_height - ROW_HEIGHT) <= 0.5, f"{view}: {name} is {outer_height:.1f}px tall")
        require(sidebar_left <= left and right <= sidebar_right + 1, f"{view}: {name} escapes the sidebar")
    for (above, rect_a), (below, rect_b) in pairwise(ordered):
        require(rect_b[1] - rect_a[1] >= ROW_HEIGHT - 0.5, f"{view}: {below} overlaps {above}")


def check_status(frame, view):
    anchors = frame["anchors"]
    require("native-status/quota" in anchors, f"{view}: quota status did not render")
    chips = [apply_rect(anchors[name]) for name in QUOTA_CHIPS if name in anchors]
    require(len(chips) == len(QUOTA_CHIPS), f"{view}: quota chips missing: {sorted(set(QUOTA_CHIPS) - set(anchors))}")
    neighbours = [apply_rect(anchors[name]) for name in ("statusWorkspace", "footer-approval", "statusToggle")
                  if name in anchors]
    for chip in chips:
        require(abs((chip[3] - chip[1]) - 20) <= 1, f"{view}: quota chip is not a 20px status chip")
        require(chip[2] <= frame["viewport"][0], f"{view}: quota chip is clipped by the window")
        for other in neighbours:
            separate = chip[2] <= other[0] or other[2] <= chip[0] or chip[3] <= other[1] or other[3] <= chip[1]
            require(separate, f"{view}: quota chip overlaps a status neighbour")


def check_no_usage_offer(frame, where):
    require(not USAGE_OFFER_ANCHORS & frame["anchors"].keys(), f"usage-stats offer visible in {where}")


def check_icons(window, frame, path):
    window.ids.move(0, 0)
    time.sleep(0.15)
    window.png(path)
    width = frame["viewport"][0]
    rgba = subprocess.check_output(["magick", str(path), "-depth", "8", "RGBA:-"], timeout=10)
    for name in ICON_ANCHORS if "rail-chat" in frame["anchors"] else MVP_ICON_ANCHORS:
        left, top, right, bottom = (round(v) for v in apply_rect(frame["anchors"][name]))
        background = rgba[(top * width + left) * 4:(top * width + left) * 4 + 3]
        inked = 0
        for y in range(top + 2, bottom - 2):
            for x in range(left + 2, right - 2):
                offset = (y * width + x) * 4
                if sum(abs(a - b) for a, b in zip(rgba[offset:offset + 3], background)) > 60:
                    inked += 1
        require(inked >= 24, f"{name} painted only {inked} glyph pixels")


def scroll_rows(window, position, clicks, button=5):
    window.ids.move_in_client(window.window, *position)
    for _ in range(clicks):
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.05)


def sidebar_list_bounds(frame):
    """The fixed sidebar header clips the scrollable rows below it."""
    anchors = frame["anchors"]
    return apply_rect(anchors["sidebar-fixed-header"])[3], apply_rect(anchors["sidebar"])[3] - 4


def reveal_row(window, name):
    """Scroll the sidebar until the row `name` sits fully inside the list, then return its frame."""
    for _ in range(60):
        frame = window.read()
        top, bottom = sidebar_list_bounds(frame)
        rect = apply_rect(frame["anchors"][name]) if name in frame["anchors"] else None
        if rect and rect[1] >= top and rect[3] <= bottom:
            return frame
        # Rows above the list's top scroll up into view; anything else is further down.
        scroll_rows(window, (170, 400), 2, button=4 if rect and rect[1] < top else 5)
        time.sleep(0.1)
    require(False, f"{name} never scrolled into the sidebar list")


def quota_calls(log):
    try:
        return json.loads(log.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return []


def set_appearance(window, appearance="Dark", glass=False):
    """Use the shell-owned controls for all lanes' look checks."""
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("appearance-" + appearance.lower())
    window.wait(lambda f: f["state"]["shell"]["appearance"] == appearance, "appearance did not update")
    time.sleep(.15)  # A warning row can disappear and move the transparency control.
    if window.read()["state"]["shell"]["transparent"] != glass:
        window.click("setting-transparent")
    shell_look(window, appearance=appearance, transparent=glass)
    window.ids.key("Escape")
    window.ready()
    time.sleep(0.2)


def activity_journey(window, out, log):
    """Activity lane: deterministic event stages, no real backend or private content."""
    # This is a disposable fixture HOME. Never read the desktop's wallpaper palette.
    fixture_home = Path(os.environ["HOME"])
    require(fixture_home.is_relative_to(out), "activity theme fixture escaped its private home")
    palette_path = fixture_home / ".local/share/wal-glass/palette.json"
    palette_path.parent.mkdir(parents=True, exist_ok=True)
    palette_path.write_text(json.dumps({"background": "#151b1d", "surface": "#1d2528", "foreground": "#f3f4ef",
        "accent": "#a9c8bb", "selection_text": "#101715", "selection_contrast": 9.0, "worst_case_body_contrast": 9.0}))

    def capture(name):
        window.ids.move(0, 0)
        time.sleep(0.12)
        window.png(out / name)

    def open_tracker(evidence=False):
        window.click("composer-activity-pill")
        window.wait(lambda f: "activity-scroll" in f["anchors"], "activity panel did not open")
        time.sleep(0.25)
        if evidence and "activity-switch" in window.read()["anchors"]:
            window.click("activity-switch")
            window.wait(lambda f: "activity-process-watch" in f["anchors"], "process evidence did not open")

    def close_tracker():
        window.ids.key("Escape")
        window.wait(lambda f: "activity-scroll" not in f["anchors"], "activity panel did not close")

    def height(frame, anchor):
        rect = apply_rect(frame["anchors"][anchor])
        return rect[3] - rect[1]

    def stack_toggle(anchor, key, wanted):
        # The composer resizes and the right sidebar slides; click the row once it rests.
        rest = []
        window.wait(lambda f: rest.append(f["anchors"].get(anchor)) or (rest[-1] is not None and rest[-3:] == [rest[-1]] * 3),
                    f"{anchor} did not settle")
        window.click(anchor)
        window.wait(lambda f: (key in f["state"]["activityStack"]["expanded"]) == wanted,
                    f"activity toggle {key} did not reach {wanted}")
        time.sleep(0.15)

    def theme(glass):
        set_appearance(window, "Walglass" if glass else "Dark", glass)

    theme(False)
    stage = log.with_name("activity-stage")
    stage.write_text("two")
    window.click("draft")
    window.ids.type_ascii("fixture activity")
    window.state(draft="fixture activity")
    window.ids.key("Return")
    window.wait(lambda f: f["state"].get("activityStack", {}).get("subagents") == 2
                and "activity-made-changes" in f["anchors"]
                and f["state"]["activityStack"]["runningProcesses"] == 1, "two subagents and supporting activity did not hydrate")
    time.sleep(0.3)
    frame = window.wait(lambda f: [c["title"] for c in f["state"]["activityStack"]["cards"]]
                        == ["Lifecycle review", "Verify session recovery after…"],
                        "session cards did not show the title, then the short fallback")
    open_tracker()
    check_session_cards(window.read(), ["reader", "tester"])
    capture("activity-two-subagents.png")
    capture("session-cards-two.png")
    close_tracker()
    # Each card says what its worker is doing, in the transcript's words.
    actions = [c["action"] for c in frame["state"]["activityStack"]["cards"]]
    require(actions == ["Reading ui.rs…", "Reading logs on archie…"], f"cards read {actions}")
    # The running turn: thinking folded, a quiet line per tool call, the
    # progress on the input's top border, and nothing else docked.
    frame = window.wait(lambda f: "transcript-thinking-live" in f["anchors"] or "transcript-thinking" in f["anchors"],
                        "the running turn shows no thinking row")
    anchors = frame["anchors"]
    require("turn-progress" in anchors, "the running turn has no top-border activity edge")
    from activity_edge_acceptance import check_flow, check_idle
    check_flow(window, out)
    require(any(k.startswith("tool-line/") for k in anchors), "the running turn shows no tool line")
    require(not any(k.startswith("transcript-thinking-text/") for k in anchors), "thinking opened with the setting off")
    capture("running-turn-thinking-collapsed.png")
    capture("activity-tools-running.png")
    from transcript_details_acceptance import set_expand_thinking
    set_expand_thinking(window, True, out)
    window.wait(lambda f: any(k.startswith("transcript-thinking-text/") for k in f["anchors"]),
                "Expand thinking did not open the live thinking")
    time.sleep(0.2)
    capture("running-turn-thinking-expanded.png")
    set_expand_thinking(window, False)
    require(window.read()["state"]["messages"][0][0] == "user", "tool events appeared before admission's user row")
    window.click("draft")
    window.ids.type_ascii("Keep the activity scope small.\nPreserve session ownership.")
    window.state(draft="Keep the activity scope small.\nPreserve session ownership.")
    time.sleep(0.2)
    stack_toggle("activity-made-changes", "review", True)
    window.wait(lambda f: "rightbar-file-2" in f["anchors"], "Made changes did not open the right sidebar")
    # Keep the compact activity stack while the complete file list is docked.
    stack_toggle("activity-made-changes", "review", False)
    require(all(name in window.read()["anchors"] for name in ("code", "draft", "composer-activity-pill", "rightbar-file-0")),
            "combined chat is missing transcript, composer, activity, or Changes")
    capture("integration-combined-dark.png")
    theme(True)
    open_tracker()
    check_session_cards(window.read(), ["reader", "tester"])
    capture("activity-glass-two-subagents.png")
    capture("session-cards-two-glass.png")
    capture("integration-combined-glass.png")
    close_tracker()
    require("rightbar-file-0" in window.read()["anchors"], "combined glass capture lost Changes")
    window.click("rightbar-close")
    theme(False)
    window.click("draft")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")

    stack_toggle("activity-todos", "todos", True)
    time.sleep(0.2)
    capture("activity-todo-shelf.png")
    stack_toggle("activity-todos", "todos", False)
    # Background commands and Stop controls are reachable from Activity evidence.
    require("activity-process-watch" not in window.read()["anchors"], "command leaked into the composer")
    open_tracker(evidence=True)
    anchors = window.read()["anchors"]
    require("activity-process-watch" in anchors and "activity-stop-process-watch" in anchors,
            "the background process has no row with Stop in Activity evidence")
    require(height(window.read(), "activity-process-watch") <= 40, "the process row grew an output tail")
    capture("activity-background-process.png")
    close_tracker()
    stack_toggle("activity-made-changes", "review", True)
    window.wait(lambda f: "activity-review" in f["anchors"], "review did not expand")
    time.sleep(0.3)
    capture("activity-made-changes.png")
    stack_toggle("activity-made-changes", "review", False)
    window.click("rightbar-close")

    stage.write_text("three")
    window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 3, "third child did not start")
    time.sleep(0.35)  # Let the review sidebar finish closing before clicking the moving tracker.
    open_tracker()
    window.wait(lambda f: "session-card/reviewer" in f["anchors"], "a third worker did not add a card")
    time.sleep(0.25)
    frame = window.read()
    check_session_cards(frame, ["reader", "reviewer", "tester"])
    require(frame["state"]["activityStack"]["thrallTree"] == [["reader", 0], ["reviewer", 1], ["tester", 0]],
            f"nested Thrall is not under its parent: {frame['state']['activityStack']['thrallTree']}")
    reader, reviewer = (apply_rect(frame["anchors"][f"session-card/{i}"]) for i in ("reader", "reviewer"))
    require(14 <= reviewer[0] - reader[0] <= 18 and reader[3] < reviewer[1],
            f"nested Thrall is not indented directly under its parent: {reader} vs {reviewer}")
    capture("activity-three-subagents.png")
    window.click("activity-stop-subagent-reader")
    window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 2, "subagent stop was not confirmed")
    time.sleep(0.25)
    # The reviewer's parent stopped: it moves to the top level, after the older tester.
    check_session_cards(window.read(), ["tester", "reviewer"])
    require(window.read()["state"]["activityStack"]["thrallTree"] == [["tester", 0], ["reviewer", 0]],
            "a Thrall whose parent stopped did not move to the top level")
    capture("activity-subagent-stopped.png")
    # A pill follows its worker in the parent's pane.
    state = window.read()["state"]
    parent, tabs = state["session"], state["tabs"]
    window.click("session-card/tester")
    window.wait(lambda f: (f["state"]["childSession"] or {}).get("session") == "activity-tester"
                and f["state"]["childSession"]["draftFocused"],
                "the worker's transcript did not open and focus")
    capture("session-card-opened.png")
    capture("subagent-tile-header.png")
    window.click("child-session-back")
    window.state(session=parent, tabs=tabs, childSession=None)

    stage.write_text("tools-done")
    window.wait(lambda f: sum(role == "tool" for role, _ in f["state"]["messages"]) == 2,
                "completed tool rows did not arrive")
    capture("activity-tools-done.png")
    # A new tile must recover the live workers through subagent.list, with no replayed starts.
    session = window.read()["state"]["session"]
    window.click("chat", from_edge=(50, 50))
    window.ids.key("w", "Control_L", "Alt_L")
    window.state(session=None)
    window.ids.key("h", "Control_L", "Shift_L")
    window.state(overlay="history")
    window.click(f"stored:{session}")
    window.state(session=session, overlay=None, running=True)
    window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 2
                and f["state"]["activityStack"]["todos"] == 7
                and f["state"]["activityStack"]["runningProcesses"] == 1, "reopened activity did not hydrate")
    window.ids.key("f", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["fullscreen"] is not None, "reopened pane did not focus")
    time.sleep(0.25)
    open_tracker()
    capture("activity-reopened-subagents.png")
    close_tracker()
    stage.write_text("finished")
    window.wait(lambda f: not f["state"]["running"] and "activity-result" in f["anchors"], "finished report did not hydrate")
    time.sleep(0.3)
    capture("activity-result-collapsed.png")
    window.click("activity-result")
    window.wait(lambda f: height(f, "activity-result") > 100, "report did not expand")
    time.sleep(0.2)
    capture("activity-result-expanded.png")
    theme(True)
    capture("activity-glass-result-expanded.png")
    theme(False)
    # The report header remains at the top of its expanded region.
    window.click("activity-result", from_edge=(100, 16))
    window.wait(lambda f: height(f, "activity-result") < 70, "report did not collapse")
    time.sleep(0.15)
    # A settled tool line unfolds its call's details inline; a second click folds them.
    check_idle(window, out)
    line = next(k for k in window.read()["anchors"] if k.startswith("tool-line/"))
    window.click(line)
    window.wait(lambda f: any(k.startswith("transcript-tool-body/") for k in f["anchors"]),
                "the tool line did not unfold its details")
    require("rightbar-panel" not in window.read()["anchors"], "a tool line opened a sidebar")
    time.sleep(0.3)
    capture("activity-tools-grouped.png")
    window.click(line)
    window.wait(lambda f: not any(k.startswith("transcript-tool-body/") for k in f["anchors"]),
                "the tool line did not fold its details")
    time.sleep(0.4)
    (out / "activity-final.json").write_text(json.dumps(window.read()), encoding="utf-8")
    # Exercise confirmed process stop; the exited row remains inspectable.
    open_tracker(evidence=True)
    window.click("activity-stop-process-watch")
    window.wait(lambda f: f["state"]["activityStack"]["runningProcesses"] == 0, "process stop was not confirmed")
    capture("activity-process-stopped.png")
    stage.unlink(missing_ok=True)


def reset_journey_chat(window):
    """Each lane starts with its original single empty tile; stored fixture chats survive."""
    window.ready()
    while window.read()["state"]["tabs"] > 1:
        count = window.read()["state"]["tabs"]
        window.ids.key("w", "Control_L", "Alt_L")
        window.wait(lambda frame: frame["state"]["tabs"] == count - 1, "journey tile did not close")
    window.ids.key("w", "Control_L", "Alt_L")
    window.state(session=None, draft="", fullscreen=None)
# Rightbar lane: each capture exercises a real GPUI control against the scoped fixture.
def rightbar_theme(window, out, glass):
    palette = Path(os.environ["HOME"]) / ".local/share/wal-glass/palette.json"
    require(palette.is_relative_to(out), "theme fixture must remain inside the acceptance home")
    palette.parent.mkdir(parents=True, exist_ok=True)
    palette.write_text(json.dumps({"background":"#181515", "surface":"#292525", "foreground":"#f5f6f8", "accent":"#a8a8a8", "selection_text":"#06090a", "selection_contrast":8, "worst_case_body_contrast":14}))
    set_appearance(window, "Walglass" if glass else "Dark", glass)


def rightbar_journey(window, out):
    set_appearance(window)
    reveal_row(window, "stored:synthetic-096")
    window.click("stored:synthetic-096")
    window.wait(lambda f: f["state"].get("session") == "synthetic-096", "rightbar chat not open")
    window.click("rightbar-toggle")
    window.wait(lambda f: "rightbar-item-3" in f["anchors"], "artifact rows missing")
    time.sleep(0.3)
    window.png(out / "rightbar-artifacts.png")
    rightbar_theme(window, out, True)
    window.png(out / "rightbar-artifacts-glass.png")
    window.click("rightbar-item-3")
    window.wait(lambda f: "rightbar-image" in f["anchors"], "inline image preview missing")
    time.sleep(0.3)
    window.png(out / "rightbar-image-glass.png")
    rightbar_theme(window, out, False)
    window.png(out / "rightbar-image.png")
    window.click("rightbar-item-1")
    window.wait(lambda f: "rightbar-preview" in f["anchors"] and "rightbar-image" not in f["anchors"], "code preview missing")
    window.png(out / "rightbar-code.png")
    window.click("rightbar-changes")
    window.wait(lambda f: "rightbar-error" in f["anchors"], "changes error did not render")
    window.png(out / "rightbar-error.png")
    window.click("rightbar-refresh")
    window.wait(lambda f: "rightbar-file-2" in f["anchors"], "changed file tree missing")
    window.png(out / "rightbar-changes.png")
    window.click("rightbar-file-0")
    window.wait(lambda f: "rightbar-preview" in f["anchors"], "diff missing")
    window.png(out / "rightbar-diff.png")
    rightbar_theme(window, out, True)
    window.png(out / "rightbar-diff-glass.png")
    rightbar_theme(window, out, False)
    window.click("rightbar-revert")
    window.wait(lambda f: "rightbar-confirm-revert" in f["anchors"], "revert confirmation missing")
    window.png(out / "rightbar-confirm.png")
    window.click("rightbar-cancel-revert")
    window.wait(lambda f: "rightbar-confirm-revert" not in f["anchors"], "revert confirmation did not cancel")
    window.click("rightbar-stage")
    window.wait(lambda f: "rightbar-commit-open" in f["anchors"], "stage did not update repository state")
    window.click("rightbar-file-0")
    window.wait(lambda f: "rightbar-preview" in f["anchors"], "staged file diff unavailable")
    window.png(out / "rightbar-staged-diff.png")
    window.click("rightbar-file-2")
    window.wait(lambda f: "rightbar-preview-error" in f["anchors"], "diff error did not render")
    window.click("rightbar-file-2")
    window.wait(lambda f: "rightbar-preview-error" not in f["anchors"] and "rightbar-preview" in f["anchors"], "diff retry did not recover")
    if window.read()["state"]["tabs"] == 1:
        window.ids.key("Return", "Control_L", "Alt_L")
        window.wait(lambda f: f["state"]["tabs"] == 2, "two-tile layout missing")
        window.ids.key("Tab", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-file-0" in f["anchors"], "changes did not follow focused tile")
    time.sleep(0.3)
    window.png(out / "rightbar-two-tiles.png")
    window.ids.key("Tab", "Control_L")
    window.wait(lambda f: f["state"].get("session") != "synthetic-096" and "rightbar-file-0" not in f["anchors"], "panel retained the other tile’s changes")
    window.png(out / "rightbar-other-tile.png")
    window.ids.key("Tab", "Control_L", "Shift_L")
    window.wait(lambda f: f["state"].get("session") == "synthetic-096" and "rightbar-file-0" in f["anchors"], "panel did not restore the focused tile’s changes")
    window.click("activity-made-changes")
    window.wait(lambda f: f["state"]["activityStack"].get("reviewFiles") == 3, "activity review did not open before commit")
    messages_before_commit = window.read()["state"]["messages"]
    window.click("rightbar-commit-open")
    window.click("rightbar-commit-editor")
    window.ids.type_ascii("Polish release panel")
    window.ids.key("Return")
    window.wait(lambda f: "rightbar-file-0" not in f["anchors"] and "rightbar-commit-editor" not in f["anchors"], "commit did not finish")
    require(window.read()["state"]["messages"] == messages_before_commit, "commit message leaked into the chat")
    window.wait(lambda f: f["state"]["activityStack"].get("changedFiles") == 0 and f["state"]["activityStack"].get("reviewFiles") == 0, "activity summary or expanded review stayed stale after committing in Changes")
    window.png(out / "rightbar-committed.png")
    window.click("rightbar-artifacts")
    window.wait(lambda f: "rightbar-item-0" in f["anchors"], "panel did not follow active tile")
    frame = window.read()
    width_before = apply_rect(frame["anchors"]["rightbar-panel"])[2] - apply_rect(frame["anchors"]["rightbar-panel"])[0]
    left, top, right, bottom = apply_rect(frame["anchors"]["rightbar-sash"])
    x, y = round((left + right) / 2), round((top + bottom) / 2)
    window.ids.move_in_client(window.window, x, y)
    window.ids.button(True)
    window.ids.move_in_client(window.window, x - 40, y)
    window.ids.button(False)
    window.wait(lambda f: apply_rect(f["anchors"]["rightbar-panel"])[2] - apply_rect(f["anchors"]["rightbar-panel"])[0] > width_before + 30, "rightbar sash did not resize")
    prefs = list((window.private / "state").glob("right-sidebar-*.json"))
    window.wait(lambda _f: len(prefs) == 1 and json.loads(prefs[0].read_text())["width"] > width_before + 30,
                "rightbar width was not saved")
    window.click("rightbar-close")
    window.wait(lambda f: "rightbar-toggle" in f["anchors"], "panel did not collapse")
    time.sleep(0.3)
    window.png(out / "rightbar-collapsed.png")
    require(json.loads(prefs[0].read_text())["open"] is False, "collapsed preference was not saved")
    window.ids.key("d", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-artifacts" in f["anchors"], "rightbar keyboard shortcut did not open")
    window.ids.key("d", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-toggle" in f["anchors"], "rightbar keyboard shortcut did not close")
    # Return to one tile so the shell journey keeps its original geometry assertions.
    window.ids.key("Tab", "Control_L")
    window.ids.key("w", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["tabs"] == 1, "temporary tile did not close")


QUOTA_RINGS = ("rightbar-quota-ring-0-5h", "rightbar-quota-ring-0-week", "rightbar-quota-ring-1-week",
               "rightbar-quota-ring-2-5h", "rightbar-quota-ring-2-week")
RIGHTBAR_TABS = ("rightbar-artifacts", "rightbar-changes", "rightbar-routines", "rightbar-quota")


def rightbar_width(frame):
    left, _, right, _ = apply_rect(frame["anchors"]["rightbar-panel"])
    return right - left


def set_rightbar_width(window, target):
    """Drag the sash; the panel clamps to 280-640px and to the window. A drag starts
    from the saved width, which can exceed the shown one, so correct until it lands."""
    frame = window.read()
    for _ in range(4):
        delta = round(rightbar_width(frame) - target)
        if abs(delta) <= 1:
            break
        left, top, right, bottom = apply_rect(frame["anchors"]["rightbar-sash"])
        x, y = round((left + right) / 2), round((top + bottom) / 2)
        window.ids.move_in_client(window.window, x, y)
        window.ids.button(True)
        window.ids.move_in_client(window.window, x + delta, y)
        window.ids.button(False)
        window.ids.move(0, 0)
        time.sleep(0.4)
        before, frame = frame, window.read()
        if rightbar_width(frame) == rightbar_width(before):
            break  # clamped
    return frame


def check_rightbar_header(frame, where):
    """Every tab is inside the panel, in order and clear of Refresh and Close.
    Returns the width the header's controls need (tabs + controls + both paddings)."""
    anchors = frame["anchors"]
    missing = [name for name in RIGHTBAR_TABS + ("rightbar-close",) if name not in anchors]
    require(not missing, f"{where}: header controls missing: {missing}")
    require("rightbar-praxis" not in anchors, f"{where}: the removed Praxis tab is back")
    panel = apply_rect(anchors["rightbar-panel"])
    tabs = [apply_rect(anchors[name]) for name in RIGHTBAR_TABS]
    controls = [apply_rect(anchors[name]) for name in ("rightbar-refresh", "rightbar-quota-refresh", "rightbar-close")
                if name in anchors]
    for name, rect in zip(RIGHTBAR_TABS + ("controls",) * len(controls), tabs + controls):
        require(panel[0] - 1 <= rect[0] and rect[2] <= panel[2] + 1, f"{where}: {name} {rect} escapes the panel {panel}")
        require(rect[2] - rect[0] >= 20, f"{where}: {name} is squeezed to {rect[2] - rect[0]:.0f}px")
    for (a, b) in pairwise(tabs + sorted(controls)):
        require(a[2] <= b[0] + 1, f"{where}: header controls overlap: {a} {b}")
    return (tabs[-1][2] - panel[0]) + (panel[2] - min(c[0] for c in controls))


def quota_header_journey(window, out):
    """The four-tab header at the widest, default and floor widths, for the Quota
    tab (icon Refresh) and the Changes tab (text Refresh where it fits)."""
    original = rightbar_width(window.read())
    needs = {}
    # Each HeaderFit step at its own lower edge (least room), plus default and floor.
    for name, target in (("wide", 640), ("labels-edge", 492), ("normal", 354), ("tight-edge", 352),
                         ("narrow", 280)):
        frame = set_rightbar_width(window, target)
        width = rightbar_width(frame)
        require(abs(width - target) <= 2 or target == 640, f"rightbar did not reach {target}px: {width}")
        needs[name] = {"width": width, "quota": check_rightbar_header(frame, f"{name} Quota")}
        window.png(out / f"rightbar-header-{name}.png")
        window.click("rightbar-changes")
        window.wait(lambda f: "rightbar-refresh" in f["anchors"], "Changes header did not paint")
        time.sleep(0.2)
        needs[name]["changes"] = check_rightbar_header(window.read(), f"{name} Changes")
        if name == "narrow":
            shell_hover(window, "rightbar-routines", settle=1.2)
            window.png(out / "rightbar-header-narrow-tooltip.png")
            window.ids.move(0, 0)
        window.click("rightbar-quota")
        window.wait(lambda f: "rightbar-quota-body" in f["anchors"], "Quota did not return")
    (out / "rightbar-header-fit.json").write_text(json.dumps(needs, indent=1), encoding="utf-8")
    set_rightbar_width(window, original)


def quota_tab_journey(window, out, log):
    """Quota tab: fork.subscriptions failure, disabled and synthetic accounts (Claude with
    both windows, OpenAI weekly-only, one stale), a ring tooltip, and the saved tab."""
    stage = log.with_name("fork-quota-stage")
    try:
        stage.write_text("fail")
        window.click("rightbar-toggle")
        window.wait(lambda f: "rightbar-quota" in f["anchors"], "right sidebar has no Quota tab")
        time.sleep(0.4)  # let the 180ms open animation settle before aiming at the tab
        window.click("rightbar-quota")
        window.wait(lambda f: "rightbar-quota-error" in f["anchors"], "a failed quota read showed no error")
        window.png(out / "rightbar-quota-error.png")
        stage.write_text("off")
        window.click("rightbar-quota-refresh")
        window.wait(lambda f: "rightbar-quota-empty" in f["anchors"] and "rightbar-quota-error" not in f["anchors"],
                    "disabled quota did not show its empty state")
        stage.write_text("accounts")
        window.click("rightbar-quota-refresh")
        frame = window.wait(lambda f: all(name in f["anchors"] for name in QUOTA_RINGS), "quota rings did not paint")
        require("rightbar-quota-ring-1-5h" not in frame["anchors"], "OpenAI shows a 5h ring it does not have")
        for name in QUOTA_RINGS:
            left, top, right, bottom = apply_rect(frame["anchors"][name])
            require(abs((right - left) - (bottom - top)) <= 1, f"{name} is not round")
        prefs = list((window.private / "state").glob("right-sidebar-*.json"))
        require(len(prefs) == 1 and json.loads(prefs[0].read_text())["tab"] == "Quota", "Quota tab was not saved")
        quota_header_journey(window, out)
        window.ids.move(0, 0)
        time.sleep(0.4)
        window.png(out / "shell-quota-tab.png")
        (out / "shell-quota-tab.json").write_text(json.dumps(window.read()), encoding="utf-8")
        shell_hover(window, "rightbar-quota-ring-0-5h", settle=1.2)
        window.png(out / "shell-quota-tab-hover.png")
        window.ids.move(0, 0)
        # At the 1024px floor the panel narrows: the header must keep Close inside it.
        window.resize("narrow")
        frame = window.wait(lambda f: f["viewport"][0] == viewports()["narrow"][0] and "rightbar-close" in f["anchors"],
                            "narrow quota tab did not repaint")
        time.sleep(0.3)
        frame = window.read()
        check_rightbar_header(frame, "1024px window")
        require(apply_rect(frame["anchors"]["rightbar-close"])[2] <= frame["viewport"][0], "Close is outside the window")
        window.png(out / "shell-quota-tab-narrow.png")
        window.resize("wide")
        window.wait(lambda f: f["viewport"][0] == viewports()["wide"][0], "wide viewport did not return")
        # Closing and reopening returns to the saved Quota tab.
        window.click("rightbar-close")
        window.wait(lambda f: "rightbar-toggle" in f["anchors"], "right sidebar did not close")
        window.ids.key("d", "Control_L", "Shift_L")
        window.wait(lambda f: "rightbar-quota-ring-0-5h" in f["anchors"], "reopening did not restore the Quota tab")
        time.sleep(0.4)  # Let the reopen animation settle before targeting the tab.
        window.click("rightbar-artifacts")
        window.wait(lambda f: "rightbar-quota-body" not in f["anchors"], "Artifacts did not replace Quota")
        window.click("rightbar-close")
        window.wait(lambda f: "rightbar-toggle" in f["anchors"], "right sidebar did not close after Quota")
    finally:
        stage.unlink(missing_ok=True)
# --- shell lane ---------------------------------------------------------------
# A valid Walglass palette (contrast fields as wal-glass writes them).
SHELL_WALGLASS = {"background": "#1b1f2a", "surface": "#262b38", "foreground": "#e8e6e3",
                  "accent": "#7aa2f7", "selection_text": "#10131a",
                  "selection_contrast": 7.2, "worst_case_body_contrast": 9.0}


def shell_shot(window, out, name, settle=0.35):
    window.ids.move(0, 0)
    time.sleep(settle)
    window.png(out / f"shell-{name}.png")
    (out / f"shell-{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


def shell_look(window, **expected):
    return window.wait(lambda f: all(f["state"]["shell"].get(k) == v for k, v in expected.items()),
                       f"shell look did not reach {expected}")


def click_setting(window, name):
    """The Settings sheet scrolls under its tab strip: bring a control fully into
    the visible part before clicking it. (Turning Transparent on adds the Blur row
    below the visible end; after that the appearance buttons sit above it.)"""
    for _ in range(20):
        frame = window.wait(lambda f: name in f["anchors"] and "dialog" in f["anchors"], f"{name} not painted")
        left, top, right, bottom = apply_rect(frame["anchors"]["dialog"])
        if "settings-content" in frame["anchors"]:
            top = apply_rect(frame["anchors"]["settings-content"])[1]
        elif "settings-tab-0" in frame["anchors"]:
            top = apply_rect(frame["anchors"]["settings-tab-0"])[3]
        rect = apply_rect(frame["anchors"][name])
        if top <= rect[1] and rect[3] <= bottom - 4:
            break
        window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
        wheel = 5 if rect[3] > bottom - 4 else 4  # X11 wheel: 5 scrolls down, 4 up
        for _ in range(2):
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, wheel, True, 0)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, wheel, False, 0)
            window.ids.lib.XFlush(window.ids.display)
            time.sleep(0.05)
        time.sleep(0.15)
    else:
        raise RuntimeError(f"{name} never scrolled into the Settings sheet")
    window.click(name)


def shell_lane(window, out):
    """Archie Glass by default, the Appearance page and every look combination."""
    first = window.read()["state"]["shell"]
    require(first["appearance"] == "Walglass" and first["transparent"] and first["blur"],
            f"first launch is not Archie Glass: {first}")
    require(first["background"] == "Blurred", f"window background is {first['background']}")
    # No wal-glass palette in the fixture home yet: Dark colors, still glass.
    require(first["walglassMissing"], "the fixture unexpectedly found a Walglass palette")
    require(first["blankRowsHidden"] == 0 or first["sidebarRows"] > 0, "sidebar observation missing")
    shell_shot(window, out, "first-launch-glass")

    window.click("sidebar-settings")
    window.state(overlay="appearance")
    shell_shot(window, out, "settings-appearance")
    click_setting(window, "appearance-light")
    shell_look(window, appearance="Light", transparent=True)
    shell_shot(window, out, "settings-light-glass")
    click_setting(window, "setting-transparent")
    shell_look(window, appearance="Light", transparent=False, background="Opaque")
    shell_shot(window, out, "settings-light-opaque")
    click_setting(window, "appearance-dark")
    shell_look(window, appearance="Dark", transparent=False)
    shell_shot(window, out, "settings-dark-opaque")
    click_setting(window, "setting-transparent")
    shell_look(window, appearance="Dark", transparent=True, background="Blurred")
    click_setting(window, "setting-blur")
    shell_look(window, transparent=True, blur=False, background="Transparent")
    click_setting(window, "setting-blur")
    shell_look(window, blur=True, background="Blurred")
    # A real wallpaper palette appears: choosing Walglass re-reads it.
    palette = Path(os.environ["HOME"]) / ".local/share/wal-glass/palette.json"
    palette.parent.mkdir(parents=True, exist_ok=True)
    palette.write_text(json.dumps(SHELL_WALGLASS), encoding="utf-8")
    click_setting(window, "appearance-walglass")
    shell_look(window, appearance="Walglass", walglassMissing=False, transparent=True)
    require(window.read()["state"]["archieGlass"], "Walglass palette did not load")
    shell_shot(window, out, "settings-walglass")
    # Auto archive is the profile's sessions.auto_archive (off in the fixture):
    # turning it on must survive a fresh config.get when Settings reopens.
    shell_look(window, autoArchiveConfig=True, autoArchive=False)
    window.click("settings-tab-1")
    window.state(settingsTab=1)
    window.click("setting-auto-archive")
    shell_look(window, autoArchive=True)
    time.sleep(0.5)
    window.ids.key("Escape")
    window.ready()
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    time.sleep(0.5)
    shell_look(window, autoArchiveConfig=True, autoArchive=True)
    shell_shot(window, out, "settings-auto-archive-on")
    window.ids.key("Escape")
    window.ready()
    shell_shot(window, out, "walglass-glass")
    shell_sidebar(window, out)
    shell_tiles(window, out)


def shell_hover(window, name, settle=1.2):
    """Rest the pointer on a control long enough for its tooltip."""
    left, top, right, bottom = apply_rect(window.wait(lambda f: name in f["anchors"], f"{name} not painted")
                                          ["anchors"][name])
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    time.sleep(settle)


def shell_visible_rows(frame, prefix="stored:synthetic-"):
    """Chat rows fully inside the sidebar's scroll viewport, top first."""
    top, bottom = sidebar_list_bounds(frame)
    found = {name: apply_rect(rect) for name, rect in frame["anchors"].items() if name.startswith(prefix)}
    visible = [name for name, rect in found.items() if rect[1] >= top and rect[3] <= bottom]
    require(visible, "no chat row is visible in the sidebar")
    return sorted(visible, key=lambda name: found[name][1])


def shell_png(window, out, name):
    window.png(out / f"shell-{name}.png")


def shell_sidebar(window, out):
    """Update badge, tooltips, hidden blank chats, archive and restore."""
    anchors = window.read()["anchors"]
    for gone in ("fullscreen", "tiling-menu-trigger"):
        require(gone not in anchors, f"{gone} is still in the sidebar")
    require("sidebar-update" in anchors, "fixture update did not show the update button")
    shell_hover(window, "layout-grid")
    shell_png(window, out, "tooltip-layout")
    shell_hover(window, "sidebar-update")
    shell_png(window, out, "update-badge")
    state = window.read()["state"]["shell"]
    require(state["blankRowsHidden"] == 2, f"blank chats not loaded/hidden: {state}")
    require(not any(name.startswith("stored:blank-") for name in window.read()["anchors"]),
            "a blank chat row was painted")
    require(state["archivedSupported"] is True, "fixture archived list was not detected")

    # Archive a chat from its row's hover action.
    victim = shell_visible_rows(window.read())[0]
    sid = victim.split(":", 1)[1]
    shell_hover(window, victim, settle=0.4)
    window.click(f"archive:{sid}")
    shell_look(window, archivedRows=[sid, "archived-003", "archived-002", "archived-001"])
    require(victim not in window.read()["anchors"], "archived chat is still in the list")

    # Archived list: open, restore one, go back.
    for _ in range(40):
        frame = window.read()
        if "sidebar-archived" in frame["anchors"]:
            break
        scroll_rows(window, (170, 400), 6)
    window.click("sidebar-archived")
    shell_look(window, archivedOpen=True)
    window.wait(lambda f: "stored:archived-001" in f["anchors"], "archived rows did not paint")
    shell_hover(window, "stored:archived-001", settle=1.2)
    shell_png(window, out, "archived-list")
    window.click("unarchive:archived-001")
    window.wait(lambda f: "archived-001" not in f["state"]["shell"]["archivedRows"], "restore did not apply")
    shell_hover(window, f"stored:{sid}", settle=0.4)
    window.click(f"unarchive:{sid}")
    window.wait(lambda f: sid not in f["state"]["shell"]["archivedRows"], "restore did not apply")
    window.click("archived-back")
    shell_look(window, archivedOpen=False)


def shell_tiles(window, out):
    """One header for a lone chat and for tiles; 1px seams where tiles meet."""
    frame = window.state(tabs=1)
    draft_close = [name for name in frame["anchors"] if name.startswith("tile-close-")]
    require(len(draft_close) == 1, f"expected one tile close button, saw {draft_close}")
    first = shell_visible_rows(frame)[0]
    window.click(first)
    window.wait(lambda f: f["state"]["session"] == first.split(":", 1)[1], "stored chat did not open")
    # Opening a chat from the sidebar replaces the lone empty draft: the chat stands alone.
    window.state(tabs=1)
    require(draft_close[0] not in window.read()["anchors"], "the empty draft stayed beside the chat")
    window.wait(lambda f: f["state"]["session"] == first.split(":", 1)[1], "stored chat lost focus")
    time.sleep(0.4)
    anchors = window.read()["anchors"]
    for gone in ("back", "forward"):
        require(gone not in anchors, f"header still has {gone}")
    shell_shot(window, out, "single-header")
    window.ids.key("d", "Control_L")
    window.wait(lambda f: "show-sidebar" in f["anchors"], "hidden sidebar left no way back")
    shell_hover(window, "show-sidebar")
    shell_png(window, out, "header-sidebar-hidden")
    window.click("show-sidebar")
    window.wait(lambda f: "sidebar" in f["anchors"], "sidebar did not come back")

    window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=2)
    shell_shot(window, out, "two-tiles", settle=0.6)
    window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=3)
    shell_shot(window, out, "three-tiles", settle=0.6)
    # The same in plain Dark.
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("appearance-dark")
    window.click("setting-transparent")
    shell_look(window, appearance="Dark", transparent=False)
    window.ids.key("Escape")
    window.state(overlay=None)
    shell_shot(window, out, "three-tiles-dark", settle=0.6)
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("appearance-walglass")
    window.click("setting-transparent")
    shell_look(window, appearance="Walglass", transparent=True)
    window.ids.key("Escape")
    window.state(overlay=None)
    for count in (2, 1):
        window.ids.key("w", "Control_L", "Alt_L")
        window.state(tabs=count)
    window.ready()
# --- end shell lane -----------------------------------------------------------


# --- shell lane, round 3: icons, sidebar push, brand, backgrounds --------------
SIDEBAR_FULL = 340  # theme::SIDEBAR at the default width


def r3_shot(window, out, name, settle=0.35):
    shell_shot(window, out, name, settle)


def r3_look(window, appearance, glass):
    """Appearance and glass via Settings; any painting is put back to Glass/Plain first."""
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("backdrop-glass" if glass else "backdrop-plain")
    shell_look(window, backdrop="Window", transparent=glass)
    window.click("appearance-" + appearance.lower())
    shell_look(window, appearance=appearance, transparent=glass)
    window.ids.key("Escape")
    window.ready()
    time.sleep(0.2)


def r3_sidebar(window):
    return window.read()["state"]["shell"]


def r3_icons(window, out):
    sheet = window.observe.with_suffix(".icon-sheet")
    sheet.touch()
    try:
        window.wait(lambda f: "icon-sheet" in f["anchors"], "icon contact sheet did not paint")
        r3_shot(window, out, "icons-sheet")
        r3_look(window, "Dark", False)
        window.wait(lambda f: "icon-sheet" in f["anchors"], "icon contact sheet did not repaint")
        r3_shot(window, out, "icons-sheet-dark")
        r3_look(window, "Light", False)
        r3_shot(window, out, "icons-sheet-light")
        r3_look(window, "Walglass", True)
    finally:
        sheet.unlink(missing_ok=True)
    window.wait(lambda f: "icon-sheet" not in f["anchors"], "icon contact sheet did not close")


def r3_layout(frame):
    """The sidebar's right edge and the leftmost tile's left edge."""
    sidebar = apply_rect(frame["anchors"]["sidebar"]) if "sidebar" in frame["anchors"] else None
    tiles = [apply_rect(rect) for name, rect in frame["anchors"].items()
             if name.startswith("tile") and name[4:].isdigit()]
    return sidebar, tiles


def r3_sidebar_push(window, out):
    """Two tiles; the sidebar slides out and the tiles shrink beside it."""
    window.ready()
    window.click("stored:transcript-polish")
    window.wait(lambda f: f["state"]["session"] == "transcript-polish" and len(f["state"]["messages"]) > 10,
                "transcript-polish did not open")
    if window.read()["state"]["tabs"] < 2:
        window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=2)
    window.wait(lambda f: f["state"]["shell"]["sidebarShown"] == SIDEBAR_FULL and not f["state"]["shell"]["sidebarMoving"],
                "sidebar is not fully open")
    time.sleep(0.4)
    frame = window.read()
    sidebar, tiles = r3_layout(frame)
    require(sidebar and tiles, "sidebar or tiles missing")
    require(all(tile[0] >= sidebar[2] - 1 for tile in tiles), f"a tile sits under the sidebar: {sidebar} {tiles}")
    open_left = min(tile[0] for tile in tiles)
    r3_shot(window, out, "sidebar-open")

    window.ids.key("d", "Control_L")
    frame = window.wait(lambda f: f["state"]["shell"]["sidebarShown"] == 0 and not f["state"]["shell"]["sidebarMoving"],
                        "sidebar did not close")
    _, tiles = r3_layout(frame)
    require(min(tile[0] for tile in tiles) < open_left - SIDEBAR_FULL + 40, "tiles did not take the sidebar's room")
    require(not frame["state"]["shell"]["sidebarOpen"], "closed state not observed")
    r3_shot(window, out, "sidebar-closed")
    # Persisted locally with the workspace (drafts state).
    def saved_closed(_frame):
        for path in (window.private / "state").rglob("*.json"):
            try:
                state = json.loads(path.read_text()).get("state", {})
            except (OSError, ValueError, AttributeError):
                continue
            if "sidebar_open" in state:
                return state["sidebar_open"] is False
        return False
    window.wait(saved_closed, "closed sidebar was not saved")

    hold = window.observe.with_suffix(".sidebar-animation-hold")
    hold.touch()
    try:
        window.ids.key("d", "Control_L")
        frame = window.wait(lambda f: f["state"]["shell"]["sidebarMoving"]
                            and 0 < f["state"]["shell"]["sidebarShown"] < SIDEBAR_FULL, "no mid-slide frame")
        shown = frame["state"]["shell"]["sidebarShown"]
        require(SIDEBAR_FULL * 0.6 < shown < SIDEBAR_FULL, f"halfway (ease-out) should be past 60%: {shown}")
        time.sleep(0.3)
        frame = window.read()
        sidebar, tiles = r3_layout(frame)
        require(all(tile[0] >= sidebar[2] - 1 for tile in tiles), "tiles overlap the sliding sidebar")
        r3_shot(window, out, "sidebar-mid", settle=0.1)
    finally:
        hold.unlink(missing_ok=True)
    window.wait(lambda f: f["state"]["shell"]["sidebarShown"] == SIDEBAR_FULL and not f["state"]["shell"]["sidebarMoving"],
                "sidebar did not finish opening")
    # Dark (plain) too.
    r3_look(window, "Dark", False)
    r3_shot(window, out, "sidebar-open-dark")
    window.ids.key("d", "Control_L")
    window.wait(lambda f: f["state"]["shell"]["sidebarShown"] == 0, "dark sidebar did not close")
    r3_shot(window, out, "sidebar-closed-dark")
    window.ids.key("d", "Control_L")
    window.wait(lambda f: f["state"]["shell"]["sidebarShown"] == SIDEBAR_FULL, "dark sidebar did not reopen")
    r3_look(window, "Walglass", True)

    # A tighter window: the sidebar narrows so the sessions keep 400px.
    viewports = window.runner.contract["viewports"]
    viewports["shell-760"] = [760, 720]
    viewports["shell-narrow"] = [600, 720]
    window.resize("shell-760")
    frame = window.wait(lambda f: f["state"]["shell"]["sidebarPushes"] and not f["state"]["shell"]["sidebarMoving"],
                        "760px window does not push")
    time.sleep(0.4)
    frame = window.read()
    sidebar, tiles = r3_layout(frame)
    require(760 - sidebar[2] >= 399, f"sessions narrower than 400px: {sidebar}")
    r3_shot(window, out, "sidebar-760")
    # Below that the sidebar slides over the sessions, without dimming them.
    window.resize("shell-narrow")
    window.wait(lambda f: not f["state"]["shell"]["sidebarPushes"], "600px window still pushes")
    window.ids.key("d", "Control_L")
    frame = window.wait(lambda f: f["state"]["shell"]["sidebarShown"] > 280 and not f["state"]["shell"]["sidebarMoving"],
                        "narrow sidebar did not slide over")
    r3_shot(window, out, "sidebar-narrow")
    window.ids.key("Escape")
    window.wait(lambda f: f["state"]["shell"]["sidebarShown"] == 0, "Escape did not close the narrow sidebar")
    window.resize("wide")
    window.wait(lambda f: f["state"]["shell"]["sidebarShown"] == SIDEBAR_FULL, "wide sidebar did not come back")
    time.sleep(0.3)


def r3_brand(window, out):
    window.ids.move(0, 0)
    frame = window.wait(lambda f: "new-chat-label" in f["anchors"], "New chat label not observed")
    button, label = (apply_rect(frame["anchors"][name]) for name in ("new-chat", "new-chat-label"))
    # 10px padding + 16px icon + 10px space (the probe sits inside the 1px border).
    require(label[0] - button[0] >= 35, f"New chat label crowds its icon: {button} {label}")
    r3_shot(window, out, "brand")
    shell_hover(window, "new-chat" if "new-chat" in window.read()["anchors"] else "sidebar-settings", settle=0.6)
    window.png(out / "shell-newchat.png")
    window.ids.move(0, 0)


def r3_backgrounds(window, out):
    """Settings > Background: thumbnails, optimistic choice, three paintings under a real chat."""
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.wait(lambda f: all(f"backdrop-{n}" in f["anchors"] for n in
                              ("glass", "plain", "hero", "conclave", "liveness", "janitor", "talk-like-me", "measured")),
                "background tiles missing")
    time.sleep(0.4)
    r3_shot(window, out, "settings-backgrounds")
    window.click("backdrop-conclave")
    # Applies in the frame after the click, before any reply could matter.
    shell_look(window, backdrop="Conclave", background="Opaque")
    window.wait(lambda f: "backdrop-veil" in f["anchors"] and "setting-transparent" not in f["anchors"],
                "Veil control did not replace the window switches")
    time.sleep(0.4)
    r3_shot(window, out, "settings-backgrounds-chosen")
    window.click("backdrop-veil-48")
    shell_look(window, backdropVeil=48)
    window.ids.key("Escape")
    window.ready()
    # Reopening Settings must show the saved choice (the profile round trip).
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    time.sleep(0.6)
    shell_look(window, backdrop="Conclave", backdropVeil=48)
    window.ids.key("Escape")
    window.ready()

    window.click("stored:transcript-polish")
    window.wait(lambda f: f["state"]["session"] == "transcript-polish", "chat did not open")
    for key, label in (("conclave", "Conclave"), ("hero", "Cathedral"), ("janitor", "Ashes"), ("talk-like-me", "Scribe"), ("measured", "Scales"), ("liveness", "Vigil")):
        window.click("sidebar-settings")
        window.state(overlay="appearance")
        window.click(f"backdrop-{key}")
        shell_look(window, backdrop=label)
        window.click("appearance-walglass")
        shell_look(window, appearance="Walglass")
        window.ids.key("Escape")
        window.ready()
        time.sleep(0.6)
        r3_shot(window, out, f"bg-{key}")
        window.click("sidebar-settings")
        window.state(overlay="appearance")
        window.click("appearance-dark")
        shell_look(window, appearance="Dark")
        window.ids.key("Escape")
        window.ready()
        time.sleep(0.4)
        r3_shot(window, out, f"bg-{key}-dark")
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("appearance-light")
    shell_look(window, appearance="Light")
    window.ids.key("Escape")
    window.ready()
    time.sleep(0.4)
    r3_shot(window, out, "bg-liveness-light")
    # A live turn: its duration carries the clock icon.
    tabs = window.read()["state"]["tabs"]
    window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=tabs + 1, session=None)
    # The fixture times the content prompt's turn (as parity_driver does).
    prompt = json.loads(Path(os.environ["PARITY_CONTENT"]).read_text(encoding="utf-8"))["prompt"]
    window.click("draft")
    window.wait(lambda f: f["anchors"].get("draft", {}).get("ax", {}).get("focused"),
                "new tile editor did not focus")
    window.ids.type_ascii(prompt)
    window.state(draft=prompt)
    window.ids.key("Return")
    window.wait(lambda f: bool(f["state"]["session"]) and not f["state"]["running"]
                and "turn-duration" in f["anchors"], "the live turn did not finish with a duration")
    time.sleep(0.3)
    r3_shot(window, out, "bg-turn-duration-light")
    r3_look(window, "Walglass", True)
    r3_shot(window, out, "turn-duration-glass")


def shell_r3_journey(window, out):
    r3_icons(window, out)
    r3_brand(window, out)
    r3_sidebar_push(window, out)
    r3_backgrounds(window, out)
    shell_look(window, backdrop="Window", appearance="Walglass", transparent=True)
# --- end shell lane, round 3 ----------------------------------------------------


# --- ux lane ------------------------------------------------------------------
def check_session_cards(frame, ids):
    """The tracker gives each live child a pill with its current action."""
    anchors = frame["anchors"]
    rects = [apply_rect(anchors[f"session-card/{ident}"]) for ident in ids]
    shown = sorted(name for name in anchors if name.startswith("session-card/"))
    require(shown == sorted(f"session-card/{ident}" for ident in ids), f"unexpected cards: {shown}")
    for ident, (_, top, _, bottom) in zip(ids, rects):
        require(52 <= bottom - top <= 58, f"pill {ident} has an unexpected height: {bottom - top}")
        action = anchors[f"session-card/{ident}"].get("text", {}).get("action", "")
        require(action, f"pill {ident} shows no current action")
    for (_, _, _, bottom), (_, top, _, _) in pairwise(rects):
        require(top > bottom, f"adjacent pills overlap: {bottom} vs {top}")
    require(not any(name.startswith("praxis-") for name in anchors), "the removed activity dock came back")
    require(not any(key.startswith("child:") for key in frame["state"]["activityStack"]["expanded"]),
            "a session card expanded")


def ux_journey(window, out):
    """Usability pass: the Settings sheet scrolls to its end, the closed right
    sidebar leaves no rail, and chat rows reveal their actions on hover.
    Kept short: the whole run must finish inside the runner's 240s timeout."""
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("settings-tab-3")
    frame = window.state(settingsTab=3)
    left, top, right, bottom = apply_rect(frame["anchors"]["dialog"])
    for _ in range(20):
        frame = window.read()
        end = frame["anchors"].get("use-electron")
        if end and apply_rect(end)[3] <= bottom - 8:
            break
        scroll_rows(window, (round((left + right) / 2), round((top + bottom) / 2)), 8)
    else:
        raise RuntimeError("the Settings sheet did not scroll to its last section")
    window.png(out / "ux-settings-scrolled.png")
    window.ids.key("Escape")
    window.ready()

    frame = window.read()
    require("rightbar-panel" not in frame["anchors"], "the closed right sidebar still paints a rail")
    toggle = apply_rect(frame["anchors"]["rightbar-toggle"])
    # A lone chat's header is the top 48px band; the opener sits at its right end.
    require(toggle[3] <= 52 and toggle[2] >= frame["viewport"][0] - 80,
            f"the right sidebar opener is not at the header's right end: {toggle}")
    shell_hover(window, "rightbar-toggle", settle=0.8)
    window.png(out / "ux-rightbar-closed.png")
    window.click("rightbar-toggle")
    window.wait(lambda f: "rightbar-artifacts" in f["anchors"] and "rightbar-toggle" not in f["anchors"],
                "the header opener did not open the right sidebar")
    # The opener vanished under the pointer: the keyboard must still work.
    window.ids.key("d", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-toggle" in f["anchors"], "focus was stranded after opening the right sidebar")
    # A second click where the panel's close button was must not close the chat.
    window.ids.key("d", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-close" in f["anchors"], "the right sidebar did not reopen")
    time.sleep(0.4)  # let the 180ms open animation settle
    frame = window.read()
    left, top, right, bottom = apply_rect(frame["anchors"]["rightbar-close"])
    spot = ((left + right) / 2, (top + bottom) / 2)
    window.click("rightbar-close")
    frame = window.wait(lambda f: "rightbar-toggle" in f["anchors"], "the right sidebar did not close")
    under = [name for name, rect in frame["anchors"].items()
             if name.startswith(("tile-close-", "rightbar-toggle"))
             and apply_rect(rect)[0] <= spot[0] <= apply_rect(rect)[2]
             and apply_rect(rect)[1] <= spot[1] <= apply_rect(rect)[3]]
    require(not any(name.startswith("tile-close-") for name in under),
            f"closing the right sidebar leaves the pointer on Close chat: {under}")

    # Any chat row will do: the transcript fixtures sit above the synthetic ones by now.
    victim = shell_visible_rows(window.read(), prefix="stored:")[0]
    shell_hover(window, victim, settle=0.6)
    window.png(out / "ux-sidebar-hover.png")
    window.ids.move(0, 0)
# --- end ux lane --------------------------------------------------------------


def first_title_journey(window, out):
    reset_journey_chat(window)
    window.click("draft")
    window.ids.type_ascii("Review the release notes today")
    window.state(draft="Review the release notes today")
    window.click("send")
    window.state(running=True)

    def named(frame):
        state = frame["state"]
        data = state["pantheon"]
        tile = data["tiles"][0]
        return (state["running"] and tile["title"] == "Release notes review"
                and any(row["id"] == tile["sid"] and row["title"] == tile["title"] for row in data["rows"]))

    window.wait(named, "first running turn did not name its header and sidebar")
    window.png(out / "first-title.png")
    window.click("stop")
    window.state(running=False)


def send_journey(window, out):
    """Exercise the actual glass controls and hold each Send state for capture."""
    reset_journey_chat(window)
    window.resize("wide")
    set_appearance(window, "Dark", True)
    palette = Path(os.environ["HOME"]) / ".local/share/wal-glass/palette.json"
    require(palette.is_relative_to(out), "palette must stay inside the fixture")
    palette.parent.mkdir(parents=True, exist_ok=True)
    palette.write_text(json.dumps(SHELL_WALGLASS), encoding="utf-8")
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    slider = "walglass-transparency"
    require(slider not in window.read()["anchors"], "slider visible in Dark")
    window.click("appearance-walglass")
    shell_look(window, walglassMissing=False, appearance="Walglass", walglassTransparency=3)
    shell_shot(window, out, "glass-default")
    shell_hover(window, f"{slider}-1", settle=.2)
    window.ids.button(True)
    window.ids.button(False)
    shell_look(window, walglassTransparency=1)
    shell_shot(window, out, "glass-min")
    shell_hover(window, f"{slider}-1", settle=.1)
    window.ids.button(True)
    try:
        shell_hover(window, f"{slider}-5", settle=.15)
        shell_look(window, walglassTransparency=5)
    finally:
        window.ids.button(False)
    shell_shot(window, out, "glass-max")
    window.click("setting-transparent")
    shell_look(window, transparent=False)
    window.wait(lambda f: slider not in f["anchors"], "slider visible on opaque background")
    window.click("setting-transparent")
    shell_look(window, transparent=True, walglassTransparency=5)
    shell_hover(window, f"{slider}-3", settle=.2)
    window.ids.button(True)
    window.ids.button(False)
    shell_look(window, walglassTransparency=3)
    window.ids.key("Escape")
    window.ready()
    shell_shot(window, out, "launcher-idle")
    shell_hover(window, "noah-home", settle=.2)
    window.png(out / "shell-launcher-hover.png")
    window.ids.button(True)
    try:
        time.sleep(.08)
        window.png(out / "shell-launcher-pressed.png")
    finally:
        window.ids.button(False)
    window.state(home=True, draftFocused=True)

    from home_actions_acceptance import exercise_home
    exercise_home(window, out)
    for theme, glass in [("Walglass", True), ("Light", False)]:
        set_appearance(window, theme, glass)
        prefix = f"send-{theme.lower()}"
        count = window.read()["state"]["acceptedSends"]
        window.click("send")
        window.state(draft="", running=False, acceptedSends=count)
        shell_shot(window, out, f"{prefix}-disabled")
        window.click("draft")
        window.ids.type_ascii("fixture hold")
        window.state(draft="fixture hold")
        shell_shot(window, out, f"{prefix}-idle")
        shell_hover(window, "send", settle=.18)
        window.png(out / f"shell-{prefix}-hover.png")
        window.ids.button(True)
        try:
            time.sleep(.08)
            window.png(out / f"shell-{prefix}-pressed.png")
        finally:
            window.ids.button(False)
        window.state(running=True, draft="", acceptedSends=count + 1)
        shell_shot(window, out, f"{prefix}-sending")
        window.click("stop")
        window.state(running=False, interrupting=False)

    for theme in ("Dark", "Walglass"):
        set_appearance(window, theme, False)
        window.click("draft")
        window.ids.type_ascii("Ready")
        window.state(draft="Ready")
        shell_shot(window, out, f"send-{theme.lower()}-opaque")
        window.ids.key("a", "Control_L")
        window.ids.key("BackSpace")
        window.state(draft="")


def ready_for_journey(window):
    frame = window.wait(lambda f: f["state"]["boot"] in ("ready", "welcome"), "fixture not ready")
    if frame["state"]["boot"] == "welcome":
        window.ids.key("Escape")
    window.ready()


def focused_chat_journey(window, out, log):
    if os.environ.get("PARITY_SESSION_AGENT_TRACKER_ONLY") == "1":
        from session_agent_tracker_acceptance import journey as session_agent_tracker
        session_agent_tracker(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_PARAGRAPHS_ONLY") == "1":
        from transcript_paragraphs import paragraphs_journey
        paragraphs_journey(window, out)
        return True
    if os.environ.get("PARITY_CODE_WRAP") == "1":
        from transcript_acceptance import code_wrap_journey
        reset_journey_chat(window)
        code_wrap_journey(window, out)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_GENUI_ROUNDS_ONLY") == "1":
        from genui_rounds_acceptance import journey as genui_rounds
        reset_journey_chat(window)
        genui_rounds(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_GOAL_ONLY") == "1":
        from goal_acceptance import journey as goal
        reset_journey_chat(window)
        goal(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_FIVE_ONLY") == "1":
        from five_acceptance import journey as five
        reset_journey_chat(window)
        five(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_REVIVE_ONLY") == "1":
        from revive_acceptance import journey as revive
        reset_journey_chat(window)
        revive(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_VOICEUX_ONLY") == "1":
        from voiceux_acceptance import journey as voiceux
        reset_journey_chat(window)
        voiceux(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_MODEL_SWITCH_ONLY") == "1":
        from model_switch_acceptance import journey as model_switch
        reset_journey_chat(window)
        model_switch(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_EMPTY_TAB_ONLY") == "1":
        from empty_tab_acceptance import journey as empty_tab
        empty_tab(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_HOME_ONLY") == "1":
        from shared_home_acceptance import journey as shared_home
        shared_home(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_SESSION_CANVAS") == "1":
        from session_canvas_acceptance import journey as session_canvas
        session_canvas(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_SESSION_REF") == "1":
        from session_ref_acceptance import journey as session_ref
        session_ref(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_PANE_PASTE") == "1":
        from pane_paste_acceptance import journey as pane_paste
        pane_paste(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_PRAXIS_VOICE") == "1":
        from praxis_voice_acceptance import journey as praxis_voice
        praxis_voice(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_SEND_ONLY") == "1":
        send_journey(window, out)
        window.png(out / "shell-quota-refreshed.png")
        first_title_journey(window, out)
        return True
    if os.environ.get("PARITY_ERROR_TRAY_ONLY"):
        from error_tray_acceptance import journey as error_tray_journey
        error_tray_journey(window, out, os.environ["PARITY_ERROR_TRAY_ONLY"])
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_PLUGINS_INVENTORY_ONLY") == "1":
        from plugins_inventory_acceptance import journey as inventory_journey
        inventory_journey(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    if os.environ.get("PARITY_ROUTINES_ONLY"):
        from routines_acceptance import journey as routines_journey
        routines_journey(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return True
    return False


def focused_update_journey(window, out):
    if os.environ.get("PARITY_UPDATE_REFRESH") == "1":
        from update_refresh_acceptance import exercise
        exercise(window, out)
        return True
    if os.environ.get("PARITY_APP_UPDATE_ONLY") == "1":
        from app_update_acceptance import exercise
        exercise(window, out)
        return True
    if os.environ.get("PARITY_UPDATER_ONLY") == "1":
        from updater_acceptance import journey as updater
        updater(window, out)
        return True
    return False


def turn_activity_focus(window, out, log, mode):
    """Turn-activity iteration (thinking, tool lines, subagent cards). `activity` runs the
    activity journey alone, `all` runs it after the transcript journey, anything else runs the
    transcript journey alone. The env name predates the rename."""
    if mode != "activity":
        from transcript_details_acceptance import transcript_details_journey
        reset_journey_chat(window)
        transcript_details_journey(window, out)
    if mode in ("activity", "all"):
        reset_journey_chat(window)
        activity_journey(window, out, log)


# Project journeys that run alone, by the flag that selects each.
#   board: its own journey ends on a relaunched window it closes itself.
#   manager: the project view, its Project Manager beside the board (`project-manager-v1`).
#   oracle: Oracle's conversation beside the overview (`home-overview-v1`); it opens its own chat.
# Each value is the journey's module and whether the chat is reset first.
PROJECT_JOURNEYS = {
    "PARITY_PROJECT_BOARD_ONLY": ("project_board_acceptance", True),
    "PARITY_PROJECT_MANAGER_ONLY": ("project_manager_acceptance", True),
    "PARITY_ORACLE_OVERVIEW_ONLY": ("oracle_overview_acceptance", False),
}


def focused_project_journey(window, out, log):
    """Run the one project journey its flag selects; false when none is selected."""
    import importlib
    for flag, (module, reset) in PROJECT_JOURNEYS.items():
        if os.environ.get(flag) == "1":
            if reset:
                reset_journey_chat(window)
            importlib.import_module(module).journey(window, out, log)
            return True
    return False


def journey(window, out, log):
    ready_for_journey(window)
    if focused_update_journey(window, out):
        return
    if focused_chat_journey(window, out, log):
        return
    if os.environ.get("PARITY_STUDIO_ONLY") == "1":
        from studio_acceptance import journey as studio
        reset_journey_chat(window)
        studio(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return
    if os.environ.get("PARITY_SMOOTH_CARET_ONLY") in ("1", "all"):
        from smooth_caret_acceptance import journey as smooth_caret
        smooth_caret(window, out)
        if os.environ["PARITY_SMOOTH_CARET_ONLY"] == "all":
            # The composer journey with a painted, gliding caret.
            reset_journey_chat(window)
            composer_journey(window, out, log)
        window.png(out / "shell-quota-refreshed.png")
        return
    if os.environ.get('PARITY_EDITOR_BASELINE'):
        from editor_acceptance import editor_baseline
        reset_journey_chat(window)
        editor_baseline(window, out)
        return
    if os.environ.get('PARITY_EDITOR_ONLY'):
        from editor_acceptance import editor_journey
        reset_journey_chat(window)
        editor_journey(window, out)
        window.png(out / 'shell-quota-refreshed.png')
        return
    require(window.read()["state"]["portalIcons"] is True, "bundled icons are not enabled")
    if os.environ.get("PARITY_PROCESS_SPILL"):
        from transcript_details_acceptance import process_spill_journey
        process_spill_journey(window, out)
        window.png(out / "shell-quota-refreshed.png")
        return
    if os.environ.get("PARITY_ARTIFACT_MEDIA"):
        # Directory of captured read-data-url replies: thumb.json and 0.json, 1.json, ...
        reset_journey_chat(window)
        set_appearance(window)
        window.click("stored:synthetic-096")
        window.wait(lambda f: f["state"].get("session") == "synthetic-096", "chat not open")
        window.click("rightbar-toggle")
        window.wait(lambda f: "rightbar-item-1" in f["anchors"], "media rows missing")
        time.sleep(0.6)
        window.png(out / "media-list.png")
        window.click("rightbar-item-0")
        window.click("rightbar-video-play")
        window.wait(lambda f: "rightbar-video-pause" in f["anchors"], "video not playing")
        window.wait(lambda f: "rightbar-video-advanced" in f["anchors"], "video never advanced past one second")
        window.png(out / "media.png")
        window.click("rightbar-video-pause")
        window.wait(lambda f: "rightbar-video-play" in f["anchors"], "video not paused")
        window.click("rightbar-item-1")
        window.wait(lambda f: "rightbar-image" in f["anchors"], "photo missing")
        return
    if os.environ.get("PARITY_RIGHTBAR_ONLY") == "1":
        # The right sidebar alone: its panel, then the tab strip at every header fit.
        reset_journey_chat(window)
        rightbar_journey(window, out)
        reset_journey_chat(window)
        quota_tab_journey(window, out, log)
        return
    if mode := os.environ.get("PARITY_PRAXIS_ONLY"):
        turn_activity_focus(window, out, log, mode)
        window.png(out / "shell-quota-refreshed.png")
        return
    if focused_project_journey(window, out, log):
        return
    if os.environ.get("PARITY_R5_ONLY"):
        # Round 5 iteration: only its own journey (the full run still ends here too).
        from r5_acceptance import journey as r5_journey, focused
        reset_journey_chat(window)
        focused(window, out, log, os.environ["PARITY_R5_ONLY"])
        window.png(out / "shell-quota-refreshed.png")
        return
    if os.environ.get("PARITY_INTEGRATION_ONLY") == "1":
        from integration_acceptance import journey as integration_journey
        integration_journey(window, out, log)
        window.click(QUOTA_CHIPS[0])
        window.wait(lambda f: "native-pane/quota/pane" in f["anchors"], "quota pane absent")
        window.click("plugin-control/refresh")
        window.wait(lambda f: quota_calls(log).count("refresh") == 1 and quota_calls(log)[-1] == "cached", "quota did not refresh")
        window.png(out / "shell-quota-refreshed.png")
        return
    if os.environ.get("PARITY_PLUGIN_FOCUS") == "1":
        from plugins_acceptance import plugins_journey
        plugins_journey(window, out, log)
        window.click(QUOTA_CHIPS[0])
        window.wait(lambda f: "native-pane/quota/pane" in f["anchors"], "quota pane absent")
        window.click("plugin-control/refresh")
        window.wait(lambda f: quota_calls(log).count("refresh") == 1 and quota_calls(log)[-1] == "cached", "quota did not refresh")
        window.png(out / "shell-quota-refreshed.png")
        return

    for view in ("wide", "narrow"):
        window.resize(view)
        frame = window.wait(lambda f: len(rows(f)) >= 20 and all(n in f["anchors"] for n in QUOTA_CHIPS),
                            f"{view}: rows and quota status did not paint")
        time.sleep(0.3)
        frame = window.read()
        check_rows(frame, view)
        check_status(frame, view)
        check_no_usage_offer(frame, f"the {view} sidebar")
        check_icons(window, frame, out / f"shell-{view}.png")
        (out / f"shell-{view}.json").write_text(json.dumps(frame), encoding="utf-8")

    window.resize("wide")
    frame = window.wait(lambda f: len(rows(f)) >= 20, "wide rows did not repaint")
    left, top, right, bottom = min(rows(frame).values(), key=lambda rect: rect[1])
    # Keep the pointer over the scroll viewport, not the row that moves out of it.
    position = (round((left + right) / 2), round((top + bottom) / 2))
    _, _, _, sidebar_bottom = apply_rect(frame["anchors"]["sidebar"])
    for _ in range(40):
        frame = window.read()
        if "load-more" in frame["anchors"] and apply_rect(frame["anchors"]["load-more"])[3] <= sidebar_bottom:
            break
        scroll_rows(window, position, 6)
    else:
        raise RuntimeError("scrolling the session list never revealed Load more")
    check_rows(window.read(), "scrolled")
    window.click("load-more")
    paged = window.wait(lambda f: len(rows(f)) == SESSION_ROWS and "load-more" not in f["anchors"],
                        "Load more did not append the second page")
    check_rows(paged, "paged")

    if "rail-notifications" in window.read()["anchors"]:
        window.click("rail-notifications")
        window.state(overlay="tray")
        check_no_usage_offer(window.read(), "the notifications tray")
        window.ids.key("Escape")
        window.ready()
    settings = "rail-settings" if "rail-settings" in window.read()["anchors"] else "sidebar-settings"
    window.click(settings)
    window.state(overlay="appearance")
    check_no_usage_offer(window.read(), "Settings")
    window.ids.key("Escape")
    window.ready()

    shell_lane(window, out)
    reset_journey_chat(window)
    shell_r3_journey(window, out)
    reset_journey_chat(window)
    ux_journey(window, out)
    reset_journey_chat(window)
    rightbar_journey(window, out)
    reset_journey_chat(window)
    quota_tab_journey(window, out, log)
    reset_journey_chat(window)
    composer_journey(window, out, log)
    from composer_round3_acceptance import journey as composer_round3
    composer_round3(window, out, log)
    from transcript_acceptance import transcript_journey
    reset_journey_chat(window)
    transcript_journey(window, out)
    from transcript_details_acceptance import transcript_details_journey, assert_list_geometry
    assert_list_geometry(window)
    reset_journey_chat(window)
    transcript_details_journey(window, out)
    reset_journey_chat(window)
    activity_journey(window, out, log)
    # The activity journey ends on a shelf Stop: Ctrl+Alt+W must still close
    # tiles (focus used to be stranded on the vanished button).
    reset_journey_chat(window)

    from editor_acceptance import editor_journey
    editor_journey(window, out)

    reset_journey_chat(window)
    from plugins_acceptance import plugins_journey
    plugins_journey(window, out, log)
    reset_journey_chat(window)
    from integration_acceptance import journey as integration_journey
    integration_journey(window, out, log)
    from r5_acceptance import journey as r5_journey
    reset_journey_chat(window)
    r5_journey(window, out, log)
    reset_journey_chat(window)
    before = quota_calls(log)
    require(before and set(before) == {"cached"}, f"quota contacted providers before Refresh: {before}")
    window.click(QUOTA_CHIPS[0])
    window.wait(lambda f: "native-pane/quota/pane" in f["anchors"], "quota chip did not open the quota pane")
    window.click("plugin-control/refresh")
    window.wait(lambda f: quota_calls(log).count("refresh") == 1
                and quota_calls(log)[-1] == "cached"
                and any(v["plugin"] == "quota" and v["surface"] == "pane" and not v["loading"] and not v["error"]
                        for v in f["state"]["nativePlugins"]),
                "explicit Refresh did not refresh once and re-read the cache")
    window.png(out / "shell-quota-refreshed.png")
    (out / "shell-quota-refreshed.json").write_text(json.dumps(window.read()), encoding="utf-8")



def composer_journey(window, out, quota_log):
    """Composer lane: real keyboard/mouse entry points with isolated synthetic I/O."""
    private = window.observe.parent
    calls_file = quota_log.with_name("composer-calls.jsonl")
    def calls():
        return [json.loads(line) for line in calls_file.read_text().splitlines()] if calls_file.exists() else []
    def shot(name):
        window.ids.move(0, 0)
        window.png(out / ("composer-" + name + ".png"))
        (out / ("composer-" + name + ".json")).write_text(json.dumps(window.read()))
    def draft(text):
        window.click("draft")
        window.ids.key("a", "Control_L")
        window.ids.type_ascii(text)
        window.state(draft=text)
    def clear():
        window.click("draft")
        window.ids.key("a", "Control_L")
        window.ids.key("BackSpace")
        window.state(draft="")
        time.sleep(0.2)

    window.ready()
    window.state(session=None, draft="")
    before = sum(call["method"] == "session.create" for call in calls())
    window.ids.key("Return", "Control_L", "Alt_L")
    window.ready()
    time.sleep(0.15)
    require(sum(call["method"] == "session.create" for call in calls()) == before,
            "an unsent new tile issued session.create")
    window.ids.key("w", "Control_L", "Alt_L")
    window.ready()
    time.sleep(0.2)
    empty = apply_rect(window.read()["anchors"]["draft"])
    window.click("draft")
    time.sleep(0.2)
    require(apply_rect(window.read()["anchors"]["draft"])[3] - apply_rect(window.read()["anchors"]["draft"])[1] <= 26,
            "focus expanded the empty editor")
    shot("empty")
    window.ids.key("Escape")
    window.wait(lambda frame: not frame["anchors"]["draft"]["ax"]["focused"], "Escape did not blur the composer")
    window.click("draft")
    animation_hold = window.observe.with_suffix(".composer-animation-hold")
    animation_hold.touch()
    window.ids.type_ascii("First line\nSecond line\nThird line\nFourth line")
    window.wait(lambda frame: 26 < (apply_rect(frame["anchors"]["draft"])[3] - apply_rect(frame["anchors"]["draft"])[1]) < 96,
                "no intermediate animated editor height was painted")
    time.sleep(0.2)
    shot("mid-animation")
    animation_hold.unlink()
    window.ids.key("End")
    window.state(draft="First line\nSecond line\nThird line\nFourth line")
    time.sleep(0.25)
    grown = apply_rect(window.read()["anchors"]["draft"])
    require(grown[3] - grown[1] > empty[3] - empty[1] + 30, "multiline input did not grow")
    shot("multiline")
    clear()
    require(apply_rect(window.read()["anchors"]["draft"])[3] - apply_rect(window.read()["anchors"]["draft"])[1] <= 26,
            "deleting text did not shrink the editor")
    draft("Composer acceptance chat")
    window.ids.key("Return")
    window.wait(lambda frame: bool(frame["state"]["session"]) and not frame["state"]["running"], "first send did not create and settle a session")
    window.click("draft")
    window.ids.key("Up")
    window.state(draft="Composer acceptance chat")
    clear()
    model_open_at = time.monotonic()
    window.click("model-pill")
    window.state(overlay="model-picker")
    window.wait(lambda frame: "model-option-Second Model" in frame["anchors"], "existing-session model picker did not open")
    print(f"Composer model click-to-observed-rows: {(time.monotonic() - model_open_at) * 1000:.1f}ms", flush=True)
    shot("model-open")
    window.click("model-option-Second Model")
    window.ready()
    window.state(composerModel="second-model")
    time.sleep(0.2)
    shot("model-chosen")
    session = window.read()["state"]["session"]
    window.ids.key("w", "Control_L")
    window.state(session=None)
    reveal_row(window, "stored:" + session)
    window.click("stored:" + session)
    window.state(composerModel="second-model", session=session)
    shot("model-reopened")
    window.click("composer-effort-track")
    window.state(effortSaving=False)
    window.ids.key("Right")
    time.sleep(0.2)
    shot("effort-slider")
    window.ids.key("Escape")
    window.state(draftFocused=True)
    window.ready()

    # The chooser's result is injected only in fixture mode; all reads and uploads are production paths.
    (private / "notes.txt").write_text("Synthetic attachment notes")
    (private / "retry.txt").write_text("Synthetic retry attachment")
    import base64
    (private / "preview.png").write_bytes(base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a3WQAAAAASUVORK5CYII="))
    (private / "composer-files.json").write_text(json.dumps([str(private / name) for name in ("notes.txt", "preview.png", "retry.txt")]))
    window.click("composer-attach")
    window.wait(lambda frame: "composer-attachment-3" in frame["anchors"], "attachment chips missing")
    shot("attachments-uploading")
    window.wait(lambda frame: any(image["error"] for image in frame["state"]["composerAttachments"]), "upload failure state missing")
    shot("attachments-error")
    window.click("composer-attachment-3")
    window.wait(lambda frame: all(image["ready"] for image in frame["state"]["composerAttachments"]), "attachment retry did not succeed")
    shot("attachments")
    draft("Review the attached files")
    window.ids.key("Return")
    window.wait(lambda frame: not frame["state"]["running"] and frame["state"]["draft"] == "", "attachment send failed")
    require(any(call["method"] == "file.attach" for call in calls()) and any(call["method"] == "image.attach_bytes" for call in calls()), "attachment RPCs missing")
    (private / "composer-mic.fixture").touch()
    window.click("composer-mic")
    window.state(composerRecording=True)
    shot("mic-recording")
    window.click("composer-mic")
    window.state(draft="Synthetic dictated text")
    shot("dictated")
    clear()
    draft("fixture hold")
    window.ids.key("Return")
    window.state(running=True, draft="")
    draft("Use the smaller change")
    gate = quota_log.with_name("composer-steer-hold")
    gate.touch()
    try:
        window.ids.key("Return")
        window.state(draft="", running=True)
        window.wait(lambda frame: any(role == "user" and text == "Use the smaller change" for role, text in frame["state"]["messages"]), "steer waited for its receipt")
        shot("steer-pending")
    finally:
        gate.unlink(missing_ok=True)
    time.sleep(0.15)
    shot("steered")
    draft("Queue this for later")
    window.ids.key("Return", "Alt_L")
    window.state(draft="", running=True)
    time.sleep(0.15)
    shot("queued")
    require(any(call["method"] == "session.steer" for call in calls()), "Enter did not steer")
    require(any(call["method"] == "prompt.submit" and call.get("queued") is True for call in calls()), "Alt+Enter did not queue")
    draft("fixture refuse steer")
    window.ids.key("Return")
    window.state(draft="fixture refuse steer", running=True)
    shot("steer-recovered")
    clear()
    terminal = quota_log.with_name("composer-stop-terminal.hold")
    failure = quota_log.with_name("composer-stop-fail")
    failure.touch()
    window.click("stop")
    window.wait(lambda f: f["state"]["running"] and not f["state"]["interrupting"] and not failure.exists(),
                "a refused Stop did not re-enable the control")
    shot("stop-refused")
    gate = quota_log.with_name("composer-stop-hold")
    gate.touch()
    terminal.touch()
    try:
        window.click("stop")
        window.state(running=True, interrupting=True)
        shot("stop-pending")
        gate.unlink()
        window.wait(lambda _: terminal.with_suffix(".received").exists(), "fixture did not send the Stop receipt")
        time.sleep(0.15)
        window.state(running=True, interrupting=True)
        shot("stop-winding-down")
    finally:
        gate.unlink(missing_ok=True)
        terminal.unlink(missing_ok=True)
    window.state(running=False, interrupting=False)
    # These themes use synthetic colors only; the user's wallpaper is never read.
    palette = Path(os.environ["HOME"]) / ".local/share/wal-glass/palette.json"
    palette.parent.mkdir(parents=True, exist_ok=True)
    palette.write_text(json.dumps({"background": "#141619", "surface": "#1b1e22", "foreground": "#f5f5f5", "accent": "#9fc5dc",
                                   "selection_text": "#101418", "selection_contrast": 9.0, "worst_case_body_contrast": 12.0}))
    set_appearance(window, "Walglass", True)
    shot("archie-glass")
    set_appearance(window)
    shot("dark")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="a normal (default-feature) build")
    parser.add_argument("output", type=Path)
    parser.add_argument("--python", type=Path, required=True)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    root = Path(__file__).resolve().parents[3]
    private = Path(tempfile.mkdtemp(prefix="private-", dir=out))
    for folder in ("home", "config", "cache", "data", "state", "runtime", "tmp"):
        (private / folder).mkdir(mode=0o700)
    log = private / "quota-calls.json"
    display_log = (out / "display.log").open("wb")
    read_fd, write_fd = os.pipe()
    xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(write_fd), "-screen", "0", "1600x1200x24", "-nolisten", "tcp"],
                            pass_fds=(write_fd,), stdout=display_log, stderr=display_log)
    os.close(write_fd)
    display = os.read(read_fd, 32).decode().strip()
    os.close(read_fd)
    env = {"PATH": os.environ["PATH"], "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC",
           "DISPLAY": f":{display}", "HOME": str(private / "home"), "TMPDIR": str(private / "tmp"),
           "HERMES_HOME": str(private / "home" / "hermes"),
           "PARITY_NATIVE_PLUGIN_FIXTURES": str(root / "apps/desktop-gpui/tests/fixtures"),
           "PARITY_NATIVE_PLUGIN_STATE": str(private / "board-state.json"),
           "PARITY_NATIVE_QUOTA_LOG": str(log),
           "PARITY_SESSION_ROWS": str(SESSION_ROWS),
           "PARITY_CONTENT": str(root / "apps/desktop-gpui/tests/fixtures/parity/content.json")}
    for key, folder in (("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache"), ("XDG_DATA_HOME", "data"),
                        ("XDG_STATE_HOME", "state"), ("XDG_RUNTIME_DIR", "runtime")):
        env[key] = str(private / folder)
    for flag in ("PARITY_SESSION_CANVAS", "PARITY_PANE_PASTE", "PARITY_STUDIO_ONLY", "PARITY_SEND_ONLY",
                 "PARITY_PRAXIS_VOICE", "PARITY_PROJECT_BOARD_ONLY", "PARITY_PROJECT_MANAGER_ONLY",
                 "PARITY_ORACLE_OVERVIEW_ONLY",
                 "PARITY_PLUGINS_INVENTORY_ONLY",
                 "PARITY_EMPTY_TAB_ONLY", "PARITY_SESSION_REF", "PARITY_HOME_ONLY", "PARITY_MODEL_SWITCH_ONLY",
                 "PARITY_GOAL_ONLY", "PARITY_GENUI_ROUNDS_ONLY", "PARITY_VOICEUX_ONLY", "PARITY_SESSION_AGENT_TRACKER_ONLY",
                 "PARITY_FIVE_ONLY", "PARITY_REVIVE_ONLY"):
        if os.environ.get(flag) == "1":
            env[flag] = "1"
    if os.environ.get("PARITY_SMOOTH_CARET_ONLY"):
        env["PARITY_SMOOTH_CARET_ONLY"] = os.environ["PARITY_SMOOTH_CARET_ONLY"]
    if os.environ.get("PARITY_ERROR_TRAY_ONLY"):
        env["PARITY_ERROR_TRAY_ONLY"] = os.environ["PARITY_ERROR_TRAY_ONLY"]
    os.environ.clear()
    os.environ.update(env)
    x11 = None
    try:
        x11 = X11()
        runner = SimpleNamespace(binary=args.binary.resolve(), extra=["--python", str(args.python.resolve())],
                                 x11=x11, private=private, compositor=None,
                                 contract={"viewports": {"wide": viewports()["wide"], "narrow": viewports()["narrow"]}})
        with Window(runner) as window:
            journey(window, out, log)
        print("Shell acceptance passed at 1280x860 and 1024x720 without Portal assets", flush=True)
    finally:
        if x11:
            x11.close()
        xvfb.terminate()
        xvfb.wait(timeout=5)
        display_log.close()


if __name__ == "__main__":
    main()
