"""Real clicks on elements from three files each put their own source line in the message box."""
import time
from pathlib import Path

from parity_driver import apply_rect, require

APP = Path(__file__).resolve().parents[1]
PANEL = 30 * 16  # GPUI reserves 30rem beside the app while the picker is open.
# (probe anchor, offset from its corner or None for its middle, file, code, lines from that code to the element)
PICKS = (
    ("new-chat", (4, 4), "sidebar_ui.rs", 'button("new-chat"', 0),
    ("composer-attach", None, "composer_ui.rs", '"plus",', -1),
    ("noah-home", (4, 4), "home_ui.rs", 'button("noah-home"', 0),
)


def expected(name, code, offset):
    """The line the pick must report, read from the source and never from the app."""
    lines = (APP / "src" / name).read_text(encoding="utf-8").splitlines()
    found = [number for number, line in enumerate(lines, 1) if code in line]
    require(len(found) == 1, f"{name} has {len(found)} lines with {code}")
    return f"apps/desktop-gpui/src/{name}:{found[0] + offset}"


def composer_right(frame):
    return apply_rect(frame["anchors"]["composer"])[2]


def start_picking(window):
    window.ids.key("c", "Control_L", "Shift_L")
    window.wait(lambda f: composer_right(f) <= f["viewport"][0] - PANEL, "the picker did not open")


def picker_closed(window):
    window.wait(lambda f: composer_right(f) > f["viewport"][0] - PANEL, "the picker did not close")


def clear(window):
    window.click("draft")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")


def journey(window, out, log):
    before = window.wait(lambda f: "composer" in f["anchors"], "no composer")["state"]
    sends, session = before["acceptedSends"], before["session"]
    clear(window)

    start_picking(window)
    window.ids.key("Escape")
    picker_closed(window)
    window.state(draft="", overlay=None)

    for anchor, corner, name, code, offset in PICKS:
        source = expected(name, code, offset)
        start_picking(window)
        window.click(anchor, from_edge=corner)
        picker_closed(window)
        window.state(draft=f"{source} ")
        print(f"picked {anchor}: {source}", flush=True)
        window.png(out / f"click-to-source-{anchor}.png")
        clear(window)
        window.ids.key("v", "Control_L")
        window.state(draft=source)
        clear(window)

    # The panel names the element under the pointer before the click.
    start_picking(window)
    left, top, _, _ = apply_rect(window.read()["anchors"]["new-chat"])
    window.ids.move_in_client(window.window, round(left + 4), round(top + 4))
    time.sleep(.3)
    window.png(out / "click-to-source-panel.png")
    window.ids.key("Escape")
    picker_closed(window)
    window.state(draft="", overlay=None, acceptedSends=sends, session=session)
    print("Click-to-source picks passed", flush=True)
