"""PARITY_ERROR_TRAY_ONLY: errors never move the chat stage; they wait in Settings.

=1 runs the tray journey against a fixture that refuses every archive.
=settings re-runs the existing Settings journeys (normal fixture) at the new size.
"""
import time

from parity_driver import apply_rect, require


def shot(window, out, name, settle=0.4):
    window.ids.move(0, 0)
    time.sleep(settle)
    window.png(out / f"error-tray-{name}.png")


def wheel(window, rect, button, clicks):
    left, top, right, bottom = rect
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(clicks):
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.05)
    time.sleep(0.3)


def refuse_archive(window, row):
    from shell_acceptance import shell_hover
    before = window.read()["state"]["errors"]
    repeats = window.read()["state"]["errorRepeats"]
    shell_hover(window, row, settle=0.4)
    window.click(f"archive:{row.split(':', 1)[1]}")
    window.wait(lambda f: f["state"]["errors"] > before or f["state"]["errorRepeats"] > repeats,
                f"refused archive of {row} was not logged")


def check_stage(window, frame, where):
    """The composer, its send button and model pill sit fully inside the window."""
    width, height = frame["viewport"]
    for name in ("composer", "send", "model-pill"):
        require(name in frame["anchors"], f"{where}: {name} not painted")
        left, top, right, bottom = apply_rect(frame["anchors"][name])
        require(0 <= top and bottom <= height and 0 <= left and right <= width,
                f"{where}: {name} is cut off at {(left, top, right, bottom)} in {width}x{height}")


def check_card(window, where):
    """Settings uses three quarters of each viewport axis within its size clamps."""
    frame = window.read()
    width, height = frame["viewport"]
    left, top, right, bottom = apply_rect(frame["anchors"]["dialog"])
    w, h = right - left, bottom - top
    expected_w = min(1360, max(680, 0.84 * width))
    expected_h = min(1040, max(520, 0.84 * height))
    # The probe can inset the outer card by its 1 px border on each side, and 84% rounds to whole px.
    require(abs(w - expected_w) <= 3 and abs(h - expected_h) <= 3,
            f"{where}: Settings is {w}x{h}, expected {expected_w:g}x{expected_h:g}")


def rows_inside(window, count, where):
    """Every tray row sits fully inside the list: nothing clipped mid-line."""
    frame = window.read()
    left, top, right, bottom = apply_rect(frame["anchors"]["error-list"])
    for index in range(count):
        name = f"error-row-{index}"
        require(name in frame["anchors"], f"{where}: {name} not painted")
        row_left, row_top, row_right, row_bottom = apply_rect(frame["anchors"][name])
        require(left - 1 <= row_left and top - 1 <= row_top and row_right <= right + 1 and row_bottom <= bottom + 1,
                f"{where}: {name} is cut off by the list")
    require("error-list-more" not in frame["anchors"], f"{where}: a fade shows with nothing below")


ERRORS_TAB = 7  # after Appearance, Chats, Status bar, System, Voice, Updates, About


def tour_tabs(window, out, suffix):
    for index, name in ((0, "appearance"), (1, "chats"), (2, "status-bar"), (3, "system"), (4, "voice"),
                        (5, "updates"), (6, "about")):
        window.click(f"settings-tab-{index}")
        window.state(settingsTab=index)
        shot(window, out, f"tab-{name}{suffix}")


def tray_journey(window, out):
    from shell_acceptance import reset_journey_chat, shell_visible_rows
    reset_journey_chat(window)
    frame = window.read()
    require(frame["state"]["errors"] == 0, f"fixture started with errors: {frame['state']['errors']}")
    clean = apply_rect(frame["anchors"]["composer"])
    check_stage(window, frame, "before errors")

    rows = shell_visible_rows(frame)
    if len(rows) < 3:
        # The Projects section can push the third chat below the fold.
        from shell_acceptance import scroll_rows
        left, top, right, bottom = apply_rect(frame["anchors"][rows[0]])
        scroll_rows(window, (round((left + right) / 2), round((top + bottom) / 2)), 4)
        frame = window.wait(lambda f: len(shell_visible_rows(f)) >= 3, "need three visible chats after scrolling")
        rows = shell_visible_rows(frame)
    # The fixture refuses with eight reasons, then repeats the last: eight
    # rows, the newest folded to ×3.
    for index in range(10):
        refuse_archive(window, rows[index % 3])
    time.sleep(0.3)
    state = window.read()["state"]
    require((state["errors"], state["errorRepeats"], state["errorsUnread"]) == (8, 3, True),
            f"tray holds {state['errors']} rows, max repeat {state['errorRepeats']}, unread {state['errorsUnread']}: {state['errorLatest']}")
    frame = window.read()
    require("settings-error-dot" in frame["anchors"], "the gear has no error dot")
    require(apply_rect(frame["anchors"]["composer"]) == clean, "an error moved the composer")
    check_stage(window, frame, "after errors")
    shot(window, out, "stage-dot")

    settings = "rail-settings" if "rail-settings" in frame["anchors"] else "sidebar-settings"
    window.click(settings)
    frame = window.state(overlay="appearance", settingsTab=ERRORS_TAB, errorsUnread=False)
    require("clear-errors" in frame["anchors"] and "error-list" in frame["anchors"], "the error list is missing")
    size = "x".join(map(str, frame["viewport"]))
    check_card(window, size)
    time.sleep(0.3)
    rows_inside(window, 8, size)
    shot(window, out, "list")

    window.ids.key("Escape")
    window.ready()
    frame = window.state(errorsUnread=False)
    require("settings-error-dot" not in frame["anchors"], "the dot stayed after Settings was opened")
    shot(window, out, "dot-cleared")

    # No unread errors: Settings opens on Appearance; every tab at full size.
    window.click(settings)
    window.state(overlay="appearance", settingsTab=0)
    tour_tabs(window, out, "")

    # Light theme: the list and a tab.
    window.click("settings-tab-0")
    window.state(settingsTab=0)
    window.click("appearance-light")
    window.wait(lambda f: f["state"]["shell"].get("appearance") == "Light", "Light did not apply")
    window.click(f"settings-tab-{ERRORS_TAB}")
    window.state(settingsTab=ERRORS_TAB)
    shot(window, out, "list-light")
    window.click("settings-tab-1")
    window.state(settingsTab=1)
    shot(window, out, "tab-chats-light")

    # Check the full harness viewport and the smaller viewport used for overflow.
    viewport = window.read()["viewport"]
    for width, height, suffix in ((1600, 1200, "-1600"), (1280, 800, "-1280")):
        window.ids.resize(window.window, width, height)
        window.viewport = [width, height]
        window.wait(lambda f: f["viewport"] == [width, height], f"window did not resize to {width}x{height}")
        time.sleep(0.4)
        check_card(window, f"{width}x{height}")
        tour_tabs(window, out, suffix)
        window.click(f"settings-tab-{ERRORS_TAB}")
        window.state(settingsTab=ERRORS_TAB)
        time.sleep(0.3)
        rows_inside(window, 8, f"{width}x{height}")
        shot(window, out, f"list{suffix}")

    # Sixteen rows overflow the 1280x800 pane: a fade says more below, and
    # goes once the list is scrolled to its end.
    window.ids.key("Escape")
    window.ready()
    rows = shell_visible_rows(window.read())
    for index in range(8):
        refuse_archive(window, rows[index % min(3, len(rows))])
    window.click(settings)
    window.state(overlay="appearance", settingsTab=ERRORS_TAB, errors=16)
    frame = window.wait(lambda f: "error-list-more" in f["anchors"], "an overflowing list shows no fade")
    rect = apply_rect(frame["anchors"]["error-list"])
    shot(window, out, "list-overflow")
    wheel(window, rect, 5, 12)
    window.wait(lambda f: "error-list-more" not in f["anchors"], "the fade stayed at the end of the list")
    shot(window, out, "list-overflow-end")

    window.click("clear-errors")
    window.state(errors=0)
    window.click("settings-tab-0")
    frame = window.state(overlay="appearance", settingsTab=0)
    require(f"settings-tab-{ERRORS_TAB}" not in frame["anchors"], "an empty tray still shows its tab")
    window.click("appearance-dark")
    window.wait(lambda f: f["state"]["shell"].get("appearance") == "Dark", "Dark did not apply")
    window.ids.key("Escape")
    window.ready()
    window.ids.resize(window.window, *viewport)
    window.viewport = viewport
    window.wait(lambda f: f["viewport"] == viewport, "window did not resize back")
    print("Error tray journey passed", flush=True)


def settings_regression(window, out):
    """The journeys that drive Settings, unchanged, against the bigger sheet."""
    from shell_acceptance import (SESSION_ROWS, reset_journey_chat, rows, scroll_rows, shell_lane,
                                  shell_r3_journey, ux_journey)
    # The full run pages in the second page of chats before these journeys
    # (shell_sidebar counts the blank chats on it).
    frame = window.wait(lambda f: len(rows(f)) >= 20, "chat rows did not paint")
    left, top, right, bottom = min(rows(frame).values(), key=lambda rect: rect[1])
    position = (round((left + right) / 2), round((top + bottom) / 2))
    sidebar_bottom = apply_rect(frame["anchors"]["sidebar"])[3]
    for _ in range(40):
        frame = window.read()
        if "load-more" in frame["anchors"] and apply_rect(frame["anchors"]["load-more"])[3] <= sidebar_bottom:
            break
        scroll_rows(window, position, 6)
    window.click("load-more")
    window.wait(lambda f: len(rows(f)) == SESSION_ROWS, "Load more did not append the second page")
    shell_lane(window, out)
    reset_journey_chat(window)
    shell_r3_journey(window, out)
    reset_journey_chat(window)
    ux_journey(window, out)
    print("Error tray settings regression passed", flush=True)


def journey(window, out, mode):
    if mode == "settings":
        settings_regression(window, out)
    else:
        tray_journey(window, out)
