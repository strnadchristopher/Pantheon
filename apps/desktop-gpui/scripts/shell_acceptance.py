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
    window.click("appearance-light")
    shell_look(window, appearance="Light", transparent=True)
    shell_shot(window, out, "settings-light-glass")
    window.click("setting-transparent")
    shell_look(window, appearance="Light", transparent=False, background="Opaque")
    shell_shot(window, out, "settings-light-opaque")
    window.click("appearance-dark")
    shell_look(window, appearance="Dark", transparent=False)
    shell_shot(window, out, "settings-dark-opaque")
    window.click("setting-transparent")
    shell_look(window, appearance="Dark", transparent=True, background="Blurred")
    window.click("setting-blur")
    shell_look(window, transparent=True, blur=False, background="Transparent")
    window.click("setting-blur")
    shell_look(window, blur=True, background="Blurred")
    # A real wallpaper palette appears: choosing Walglass re-reads it.
    palette = Path(os.environ["HOME"]) / ".local/share/wal-glass/palette.json"
    palette.parent.mkdir(parents=True, exist_ok=True)
    palette.write_text(json.dumps(SHELL_WALGLASS), encoding="utf-8")
    window.click("appearance-walglass")
    shell_look(window, appearance="Walglass", walglassMissing=False, transparent=True)
    require(window.read()["state"]["archieGlass"], "Walglass palette did not load")
    shell_shot(window, out, "settings-walglass")
    # Auto archive is the profile's sessions.auto_archive (off in the fixture):
    # turning it on must survive a fresh config.get when Settings reopens.
    shell_look(window, autoArchiveConfig=True, autoArchive=False)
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


def shell_visible_rows(frame):
    """Chat rows fully inside the sidebar's scroll viewport, top first."""
    _, top, _, bottom = apply_rect(frame["anchors"]["sidebar"])
    visible = [name for name, rect in rows(frame).items() if rect[1] >= top + 150 and rect[3] <= bottom - 4]
    require(visible, "no chat row is visible in the sidebar")
    return sorted(visible, key=lambda name: rows(frame)[name][1])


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
    # Opening a chat adds a tile; close the empty draft so the chat stands alone.
    window.click(draft_close[0])
    window.state(tabs=1)
    window.wait(lambda f: f["state"]["session"] == first.split(":", 1)[1], "stored chat lost focus")
    time.sleep(0.4)
    anchors = window.read()["anchors"]
    for gone in ("back", "forward"):
        require(gone not in anchors, f"header still has {gone}")
    shell_shot(window, out, "single-header")
    window.ids.key("b", "Control_L")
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

    shell_lane(window, out)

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
