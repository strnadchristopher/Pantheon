"""Round 5 client lane: real keyboard and mouse against the synthetic fixture.

Each step drives the release binary the way Christopher does and saves
`r5-*.png` screenshots. Kept brisk: the whole run shares the runner's timeout.
"""
import json
import time

from parity_driver import apply_rect, require


STEPS = {}


def step(function):
    STEPS[function.__name__] = function
    return function


def shot(window, out, name, settle=0.3):
    window.ids.move(0, 0)
    time.sleep(settle)
    window.png(out / f"r5-{name}.png")
    (out / f"r5-{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


@step
def editor_edges(window, out):
    from editor_acceptance import editor_vertical
    from shell_acceptance import reset_journey_chat
    reset_journey_chat(window)
    window.resize("wide")
    editor_vertical(window, out)
    clear_tiles(window)
    reset_journey_chat(window)


@step
def tile_keys(window, out):
    """Ctrl+Alt+Arrow moves between chats with two and three tiles, in every
    direction, from a composer holding text; Shift moves the tile."""
    from shell_acceptance import reset_journey_chat
    reset_journey_chat(window)
    window.click("layout-columns")
    window.state(layout="columns")
    if window.read()["state"]["flipped"]:
        window.click("flip")
    window.state(flipped=False)

    def press(key, *mods):
        window.ids.key(key, "Control_L", "Alt_L", *mods)

    # Two tiles, side by side; the new tile is active and its composer focused.
    window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=2)
    window.wait(lambda f: f["state"]["activeTile"] == 1, "the new tile is not active")
    window.click("draft")
    window.ids.type_ascii("half a thought")
    window.state(draft="half a thought", draftFocused=True)
    press("Left")
    window.wait(lambda f: f["state"]["activeTile"] == 0 and f["state"]["draft"] == "",
                "Ctrl+Alt+Left from a composer with text did not move to the left chat")
    require(window.read()["state"]["draftFocused"], "the left chat's composer did not take focus")
    window.ids.type_ascii("left")
    window.state(draft="left")
    press("Right")
    window.wait(lambda f: f["state"]["activeTile"] == 1 and f["state"]["draft"] == "half a thought",
                "Ctrl+Alt+Right did not come back with the draft intact")
    # Past the right edge it wraps to the first chat; Left wraps back.
    press("Right")
    window.wait(lambda f: f["state"]["activeTile"] == 0 and f["state"]["draft"] == "left", "Right did not wrap")
    press("Left")
    window.wait(lambda f: f["state"]["activeTile"] == 1, "Left did not wrap")

    # Three tiles in a grid: two on top, one below (or the reverse); Up and
    # Down move spatially.
    window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=3)
    window.wait(lambda f: f["state"]["activeTile"] == 2, "the third tile is not active")
    window.click("layout-grid")
    window.state(layout="grid")
    window.click("draft")
    window.ids.type_ascii("third")
    window.state(draft="third", draftFocused=True)
    shot(window, out, "tiles-three-grid")
    seen = {}
    for key in ("Up", "Down", "Left", "Right"):
        before = window.read()["state"]["activeTile"]
        press(key)
        time.sleep(0.25)
        after = window.read()["state"]["activeTile"]
        seen[key] = [before, after]
    moved = [key for key, (a, b) in seen.items() if a != b]
    require({"Up", "Down"} & set(moved), f"Up/Down never moved in a three-tile grid: {seen}")
    require({"Left", "Right"} & set(moved), f"Left/Right never moved in a three-tile grid: {seen}")
    # Columns: three across, Left and Right walk all three.
    window.click("layout-columns")
    window.state(layout="columns")
    window.click("draft")
    start = window.read()["state"]["activeTile"]
    walk = [start]
    for _ in range(3):
        press("Right")
        window.wait(lambda f: f["state"]["activeTile"] != walk[-1], "Ctrl+Alt+Right did not move in columns")
        walk.append(window.read()["state"]["activeTile"])
    require(sorted(walk[:3]) == [0, 1, 2] and walk[3] == start, f"Right did not visit every column: {walk}")
    require(window.read()["state"]["draftFocused"], "composer focus was lost while moving")
    shot(window, out, "tiles-three-columns")
    # Shift moves the tile itself: the active chat swaps places.
    index = window.read()["state"]["activeTile"]
    draft = window.read()["state"]["draft"]
    for key in ("Up", "Left", "Right", "Down"):
        press(key, "Shift_L")
        time.sleep(0.25)
        if window.read()["state"]["activeTile"] != index:
            break
    window.wait(lambda f: f["state"]["activeTile"] != index and f["state"]["draft"] == draft,
                "Ctrl+Alt+Shift+Arrow did not move the tile")
    shot(window, out, "tiles-moved")
    # Under a sheet the keys are inert.
    window.ids.key("p", "Control_L")
    window.state(overlay="palette")
    index = window.read()["state"]["activeTile"]
    press("Left")
    time.sleep(0.2)
    require(window.read()["state"]["activeTile"] == index, "Ctrl+Alt+Left moved tiles under the palette")
    window.ids.key("Escape")
    window.ready()
    (out / "r5-tile-keys.json").write_text(json.dumps({"grid": seen, "columns": walk}), encoding="utf-8")
    clear_tiles(window)
    reset_journey_chat(window)


def clear_tiles(window):
    """Empty every tile's composer so closing them parks no drafts."""
    for _ in range(window.read()["state"]["tabs"]):
        window.click("draft")
        window.ids.key("a", "Control_L")
        window.ids.key("BackSpace")
        window.state(draft="")
        window.ids.key("Right", "Control_L", "Alt_L")
        time.sleep(0.15)


def journey(window, out, log):
    for function in STEPS.values():
        function(window, out)


def focused(window, out, log, names):
    """PARITY_R5_ONLY=1 runs every step; a comma list runs just those."""
    for name, function in STEPS.items():
        if names == "1" or name in names.split(","):
            function(window, out)
