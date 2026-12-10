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
QUOTA_CHIPS = ("plugin-control/quota-status/anthropic", "plugin-control/quota-status/openai-codex")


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
    # Released MVP intentionally hides the full-shell rail. Check the icons it exposes.
    visible_icons = [name for name in (*ICON_ANCHORS, "sidebar-settings", "sidebar-update") if name in frame["anchors"]]
    require(len(visible_icons) >= 2, "shell exposed no settings/update icons")
    for name in visible_icons:
        left, top, right, bottom = (round(v) for v in apply_rect(frame["anchors"][name]))
        background = rgba[(top * width + left) * 4:(top * width + left) * 4 + 3]
        inked = 0
        for y in range(top + 2, bottom - 2):
            for x in range(left + 2, right - 2):
                offset = (y * width + x) * 4
                if sum(abs(a - b) for a, b in zip(rgba[offset:offset + 3], background)) > 60:
                    inked += 1
        require(inked >= 24, f"{name} painted only {inked} glyph pixels")


def scroll_rows(window, position, clicks):
    window.ids.move_in_client(window.window, *position)
    for _ in range(clicks):
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.05)


def quota_calls(log):
    try:
        return json.loads(log.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return []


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

    def height(frame, anchor):
        rect = apply_rect(frame["anchors"][anchor])
        return rect[3] - rect[1]

    def stack_toggle(anchor, key, wanted):
        window.click(anchor)
        window.wait(lambda f: (key in f["state"]["activityStack"]["expanded"]) == wanted,
                    f"activity toggle {key} did not reach {wanted}")
        time.sleep(0.15)

    def theme(glass):
        window.click("sidebar-settings" if "sidebar-settings" in window.read()["anchors"] else "rail-settings")
        window.state(overlay="appearance")
        window.click("theme-archie" if glass else "theme-portal")
        if not glass:
            window.click("theme-dark")
        window.ids.key("Escape")
        window.state(overlay=None, archieGlass=glass)
        time.sleep(0.2)

    stage = log.with_name("activity-stage")
    stage.write_text("two")
    window.click("draft")
    window.ids.type_ascii("fixture activity")
    window.state(draft="fixture activity")
    window.ids.key("Return")
    window.wait(lambda f: f["state"].get("activityStack", {}).get("subagents") == 2
                and "activity-made-changes" in f["anchors"]
                and "activity-process-watch" in f["anchors"], "two subagents and supporting activity did not hydrate")
    time.sleep(0.3)
    capture("activity-two-subagents.png")
    capture("activity-tools-running.png")
    require(window.read()["state"]["messages"][0][0] == "user", "tool events appeared before admission's user row")
    theme(True)
    capture("activity-glass-two-subagents.png")
    theme(False)

    stack_toggle("activity-subagent-reader", "child:reader", True)
    window.wait(lambda f: "activity-subagent-detail" in f["anchors"], "subagent detail did not expand")
    time.sleep(0.25)
    capture("activity-expanded-subagent.png")
    stack_toggle("activity-subagent-reader", "child:reader", False)
    stack_toggle("activity-todos", "todos", True)
    time.sleep(0.2)
    capture("activity-todo-shelf.png")
    stack_toggle("activity-todos", "todos", False)
    stack_toggle("activity-process-watch", "process:watch", True)
    time.sleep(0.2)
    capture("activity-background-process.png")
    stack_toggle("activity-process-watch", "process:watch", False)
    stack_toggle("activity-made-changes", "review", True)
    window.wait(lambda f: "activity-review" in f["anchors"], "review did not expand")
    time.sleep(0.3)
    capture("activity-made-changes.png")
    stack_toggle("activity-made-changes", "review", False)

    stage.write_text("three")
    window.wait(lambda f: "activity-subagents-summary" in f["anchors"], "three workers did not collapse")
    capture("activity-three-subagents.png")
    window.click("activity-subagents-summary")
    window.wait(lambda f: "activity-subagent-reviewer" in f["anchors"], "worker group did not expand")
    capture("activity-three-expanded.png")
    window.click("activity-stop-subagent-reader")
    window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 2, "subagent stop was not confirmed")
    time.sleep(0.25)
    capture("activity-subagent-stopped.png")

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
    capture("activity-reopened-subagents.png")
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
    window.click("activity-tools")
    window.wait(lambda f: height(f, "activity-tools") > 65, "tool group did not expand")
    time.sleep(0.2)
    capture("activity-tools-grouped.png")
    window.click("activity-tools", from_edge=(100, 48))
    window.wait(lambda f: height(f, "activity-tools") > 140, "tool arguments did not expand")
    time.sleep(0.2)
    capture("activity-tools-expanded.png")
    (out / "activity-final.json").write_text(json.dumps(window.read()), encoding="utf-8")
    # Exercise confirmed process stop; the exited row remains inspectable.
    window.click("activity-stop-process-watch")
    window.wait(lambda f: f["state"]["activityStack"]["runningProcesses"] == 0, "process stop was not confirmed")
    capture("activity-process-stopped.png")
    stage.unlink(missing_ok=True)


def journey(window, out, log):
    frame = window.wait(lambda f: f["state"]["boot"] in ("ready", "welcome"), "fixture not ready")
    if frame["state"]["boot"] == "welcome":
        window.ids.key("Escape")
    window.ready()
    require(window.read()["state"]["portalIcons"] is True, "bundled icons are not enabled")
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
    window.click("rail-settings" if "rail-settings" in window.read()["anchors"] else "sidebar-settings")
    window.state(overlay="appearance")
    check_no_usage_offer(window.read(), "Settings")
    window.ids.key("Escape")
    window.ready()

    activity_journey(window, out, log)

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
           "PARITY_CONTENT": str(root / "tools/gpui-parity/fixtures/content.json")}
    for key, folder in (("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache"), ("XDG_DATA_HOME", "data"),
                        ("XDG_STATE_HOME", "state"), ("XDG_RUNTIME_DIR", "runtime")):
        env[key] = str(private / folder)
    os.environ.clear()
    os.environ.update(env)
    x11 = None
    try:
        x11 = X11()
        runner = SimpleNamespace(binary=args.binary.resolve(), extra=["--python", str(args.python.resolve())],
                                 x11=x11, private=private, compositor=None,
                                 contract={"viewports": {"wide": VIEWPORTS["wide"], "narrow": VIEWPORTS["narrow"]}})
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
