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
                "nav-routines", "rail-updates", "rail-notifications", "rail-settings", "sidebar-settings", "layout-grid")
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
    visible = [name for name in ICON_ANCHORS if name in frame["anchors"]]
    require(visible, "no visible shell icon controls")
    for name in visible:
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


# Rightbar lane: each capture exercises a real GPUI control against the scoped fixture.
def rightbar_theme(window, out, glass):
    palette = Path(os.environ["HOME"]) / ".local/share/wal-glass/palette.json"
    require(palette.is_relative_to(out), "theme fixture must remain inside the acceptance home")
    palette.parent.mkdir(parents=True, exist_ok=True)
    palette.write_text(json.dumps({"background":"#181515", "surface":"#292525", "foreground":"#f5f6f8", "accent":"#a8a8a8", "selection_text":"#06090a", "selection_contrast":8, "worst_case_body_contrast":14}))
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("theme-archie" if glass else "theme-portal")
    window.wait(lambda f: f["state"]["archieGlass"] == glass, "theme did not change")
    window.ids.key("Escape")
    window.ready()


def rightbar_journey(window, out):
    window.click("stored:synthetic-096")
    window.wait(lambda f: f["state"].get("session") == "synthetic-096", "rightbar chat not open")
    window.click("rightbar-toggle")
    window.wait(lambda f: "rightbar-item-3" in f["anchors"], "artifact rows missing")
    time.sleep(0.3)
    window.png(out / "rightbar-artifacts.png")
    rightbar_theme(window, out, True)
    window.png(out / "rightbar-artifacts-glass.png")
    window.click("rightbar-item-0")
    window.wait(lambda f: "rightbar-image" in f["anchors"], "inline image preview missing")
    time.sleep(0.3)
    window.png(out / "rightbar-image-glass.png")
    rightbar_theme(window, out, False)
    window.png(out / "rightbar-image.png")
    window.click("rightbar-item-2")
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
    messages_before_commit = window.read()["state"]["messages"]
    window.click("rightbar-commit-open")
    window.click("rightbar-commit-editor")
    window.ids.type_ascii("Polish release panel")
    window.ids.key("Return")
    window.wait(lambda f: "rightbar-file-0" not in f["anchors"] and "rightbar-commit-editor" not in f["anchors"], "commit did not finish")
    require(window.read()["state"]["messages"] == messages_before_commit, "commit message leaked into the chat")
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
    require(len(prefs) == 1 and json.loads(prefs[0].read_text())["width"] > width_before + 30, "rightbar width was not saved")
    window.click("rightbar-close")
    window.wait(lambda f: "rightbar-toggle" in f["anchors"], "panel did not collapse")
    time.sleep(0.3)
    window.png(out / "rightbar-collapsed.png")
    require(json.loads(prefs[0].read_text())["open"] is False, "collapsed preference was not saved")
    window.ids.key("b", "Control_L", "Alt_L")
    window.wait(lambda f: "rightbar-artifacts" in f["anchors"], "rightbar keyboard shortcut did not open")
    window.ids.key("b", "Control_L", "Alt_L")
    window.wait(lambda f: "rightbar-toggle" in f["anchors"], "rightbar keyboard shortcut did not close")
    # Return to one tile so the shell journey keeps its original geometry assertions.
    window.ids.key("Tab", "Control_L")
    window.ids.key("w", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["tabs"] == 1, "temporary tile did not close")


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
    rightbar_journey(window, out)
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
    window.click("sidebar-settings" if "sidebar-settings" in window.read()["anchors"] else "rail-settings")
    window.state(overlay="appearance")
    check_no_usage_offer(window.read(), "Settings")
    window.ids.key("Escape")
    window.ready()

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
