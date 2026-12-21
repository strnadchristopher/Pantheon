"""PARITY_GENUI_GALLERY_ONLY=1: every GenUI block type drawn in a chat reply, for the eye.

Synthetic fixture only (`genui_gallery_fixture.py`). Each gallery board is drawn alone in a fresh chat and
captured page by page, top to bottom, in Dark and Light at 1024x720 and at the largest window (1600x1160);
the reference board also in a glass theme. Then the same look where blocks also live: the Today page and a
kept board in the side pane. Checks are structural (every block painted, nothing wider than the chat column);
the screenshots are the evidence a person reads.
"""
import os
import time

from genui_gallery_fixture import GALLERY
from parity_driver import apply_rect, require

SIZES = {"narrow": [1024, 720], "largest": [1600, 1160]}


def wheel(window, clicks, up):
    for _ in range(clicks):
        button = 4 if up else 5
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(.03)


def rect(frame, name):
    return apply_rect(frame["anchors"][name])


def send(window, text):
    window.click("draft")
    window.ids.type_ascii(text)
    window.state(draft=text)
    window.ids.key("Return")


def loaded(frame, address):
    return any(row["plugin"] == "hermes-genui" and row["resource"] == address and not row["loading"]
               for row in frame["state"].get("nativePlugins") or [])


def pages(window, out, stem, count):
    """Scroll the board's first block to the top, then capture a page at a time down to its last block."""
    first, last = "plugin-node/0", f"plugin-node/{count - 1}"
    frame = window.wait(lambda f: first in f["anchors"] and last in f["anchors"], f"{stem}: blocks not painted")
    view = rect(frame, "transcript-viewport")
    left, _, right, _ = view
    window.ids.move_in_client(window.window, round((left + right) / 2), round((view[1] + view[3]) / 2))
    for _ in range(80):
        frame = window.read()
        if rect(frame, first)[1] >= view[1] + 8:
            break
        wheel(window, 1, up=True)
    time.sleep(.3)
    for page in range(10):
        frame = window.read()
        board = [rect(frame, n) for n in frame["anchors"] if n.startswith("plugin-node/") and "/" not in n[12:]]
        require(all(b[2] <= view[2] + 1 for b in board), f"{stem}: a block is wider than the chat column")
        window.ids.move(0, 0)
        time.sleep(.25)
        window.png(out / f"{stem}-{page}.png")
        if rect(frame, last)[3] <= view[3] - 4:
            return
        window.ids.move_in_client(window.window, round((left + right) / 2), round((view[1] + view[3]) / 2))
        top = rect(frame, first)[1]
        for _ in range(60):
            wheel(window, 1, up=False)
            moved = window.read()
            if top - rect(moved, first)[1] >= (view[3] - view[1]) * .8 or rect(moved, last)[3] <= view[3] - 4:
                break
        time.sleep(.3)


def board(window, out, name, look):
    from shell_acceptance import reset_journey_chat
    address, _, blocks = GALLERY[name]
    reset_journey_chat(window)
    send(window, f"fixture genui gallery {name}")
    window.wait(lambda f: loaded(f, address) and not f["state"]["running"], f"the {name} board did not draw")
    time.sleep(.4)
    pages(window, out, f"genui-gallery-{name}-{look}", len(blocks))


def surfaces(window, out, look):
    """The Today page and a kept board in the side pane carry the same look."""
    from plugins_acceptance import command, loaded as surface_loaded
    command(window, "Open Today", "native-nav/hermes-genui/open-today")
    surface_loaded(window, "today")
    window.png(out / f"genui-gallery-today-{look}.png")
    window.ids.key("Escape")
    window.ready()
    command(window, "Open board pane", "native-nav/hermes-genui/open-pane")
    surface_loaded(window, "board")
    time.sleep(.3)
    window.png(out / f"genui-gallery-pane-{look}.png")
    window.click("native-pane-close")
    window.wait(lambda f: "native-pane/hermes-genui/board" not in f["anchors"], "the board pane did not close")
    window.ready()


def plan(window, out, look):
    """The reference board inside a project's Project Manager conversation, beside its board."""
    from project_manager_acceptance import PROJECT, board as project
    window.click("projects-menu")
    window.wait(lambda f: f"projects-menu-item:{PROJECT}" in f["anchors"], "the Projects menu did not expand")
    window.click(f"projects-menu-item:{PROJECT}")
    window.wait(lambda f: project(f)["open"] and project(f)["settled"] and "pm-stage" in f["anchors"],
                "the project did not open")
    address, _, blocks = GALLERY["reference"]
    send(window, "fixture genui gallery reference")
    window.wait(lambda f: loaded(f, address) and not f["state"]["running"], "the plan board did not draw")
    time.sleep(.4)
    pages(window, out, f"genui-gallery-plan-{look}", len(blocks))
    window.ids.key("Escape")
    window.wait(lambda f: not project(f)["open"], "Escape did not close the project view")
    window.ready()


LOOKS = {"dark-narrow": ("Dark", False, "narrow"), "light-narrow": ("Light", False, "narrow"),
         "dark-largest": ("Dark", False, "largest"), "light-largest": ("Light", False, "largest"),
         "glass-largest": ("Dark", True, "largest"), "glass-light-largest": ("Light", True, "largest")}


def journey(window, out, log):
    """PARITY_GENUI_GALLERY_BOARDS and PARITY_GENUI_GALLERY_LOOKS ("+" lists: lane splits commas) pick a slice: the whole
    gallery in every look does not fit one 150 s accept run. `surfaces` as a board adds Today and the pane; `plan` a project's Project Manager chat."""
    from shell_acceptance import set_appearance
    wanted = os.environ.get("PARITY_GENUI_GALLERY_BOARDS", "reference").replace(",", "+").split("+")
    names = [n for n in wanted if n in GALLERY]
    looks = [k for k in os.environ.get("PARITY_GENUI_GALLERY_LOOKS", "dark-narrow").replace(",", "+").split("+") if k in LOOKS]
    for look in looks:
        theme, glass, size = LOOKS[look]
        window.runner.contract["viewports"][size] = SIZES[size]
        window.resize(size)
        set_appearance(window, theme, glass)
        for name in names:
            board(window, out, name, look)
        if "surfaces" in wanted:
            surfaces(window, out, look)
        if "plan" in wanted:
            plan(window, out, look)
