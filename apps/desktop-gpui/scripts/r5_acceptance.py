"""Round 5 client lane: real keyboard and mouse against the synthetic fixture.

Each step drives the release binary the way Christopher does and saves
`r5-*.png` screenshots. Kept brisk: the whole run shares the runner's timeout.
"""
import json
import time
from pathlib import Path

from parity_driver import Unavailable, apply_rect, require

# The fixture's flag files live beside its quota log (set by `journey`).
FLAGS = {"dir": None}


def flag(name, on=True):
    directory = FLAGS["dir"]
    assert directory is not None, "journey() sets the fixture's flag directory first"
    path = Path(directory) / name
    if on:
        path.touch()
    else:
        path.unlink(missing_ok=True)


def r5(window):
    return window.read()["state"]["pantheon"]


def rows_by_id(window):
    return {row["id"]: row for row in r5(window)["rows"]}


def hover(window, name, settle=0.25):
    frame = window.wait(lambda f: name in f["anchors"], f"{name} not painted")
    left, top, right, bottom = apply_rect(frame["anchors"][name])
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    time.sleep(settle)


def wheel(window, name, clicks, button=5):
    hover(window, name, settle=0.05)
    for _ in range(clicks):
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.04)


def in_view(frame, name):
    if name not in frame["anchors"]:
        return False
    _, top, _, bottom = apply_rect(frame["anchors"][name])
    # The Settings sheet ends ~75px above the window's bottom edge.
    return top >= 130 and bottom <= frame["viewport"][1] - 90


def scroll_to(window, name, over):
    """Wheel the settings sheet until `name` sits inside the window."""
    tab = 5 if "update-channel" in name else 1 if name.startswith(("project-", "helper-")) else None
    if tab is not None and window.read()["state"].get("settingsTab") != tab:
        window.click(f"settings-tab-{tab}")
        window.state(settingsTab=tab)
    for _ in range(16):
        frame = window.read()
        if in_view(frame, name):
            return
        down = name not in frame["anchors"] or apply_rect(frame["anchors"][name])[1] > frame["viewport"][1] / 2
        # Wheel at mid-height over the sheet's column (whatever anchor is still known).
        known = next((n for n in (name, over, "appearance-dark", "project-new") if n in frame["anchors"]), None)
        left, _, right, _ = apply_rect(frame["anchors"][known]) if known else (600, 0, 700, 0)
        window.ids.move_in_client(window.window, round((left + right) / 2), round(frame["viewport"][1] / 2))
        for _ in range(3):
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5 if down else 4, True, 0)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5 if down else 4, False, 0)
            window.ids.lib.XFlush(window.ids.display)
            time.sleep(0.04)
        time.sleep(0.1)
    raise AssertionError(f"{name} never scrolled into view")


def visible_row(window, predicate, reason):
    """A painted chat row (sid) whose round 5 view matches, wheeling the
    list down when none is on screen (more fixture chats push rows lower)."""
    from shell_acceptance import sidebar_list_bounds
    for _ in range(8):
        frame = window.read()
        list_top, list_bottom = sidebar_list_bounds(frame)
        for row in frame["state"]["pantheon"]["rows"]:
            anchor = frame["anchors"].get(f"stored:{row['id']}")
            rect = apply_rect(anchor) if anchor else None
            if rect and list_top <= rect[1] and rect[3] <= list_bottom and predicate(row):
                return row["id"]
        left, top, right, bottom = apply_rect(frame["anchors"]["sidebar"])
        window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
        for _ in range(3):
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, True, 0)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, False, 0)
            window.ids.lib.XFlush(window.ids.display)
            time.sleep(0.04)
        time.sleep(0.2)
    raise AssertionError(reason)


def open_menu(window, sid):
    from shell_acceptance import reveal_row
    # Pinning or filing the chat just before this can still be moving its row: aim again if it did.
    for _ in range(4):
        reveal_row(window, f"stored:{sid}")
        hover(window, f"stored:{sid}")
        if f"more:{sid}" in window.read()["anchors"]:
            break
    window.click(f"more:{sid}")
    window.wait(lambda f: (f["state"]["pantheon"]["menu"] or {}).get("sid") == sid, "row menu did not open")


STEPS = {}


def step(function):
    STEPS[function.__name__] = function
    return function


def shot(window, out, name, settle=0.3, park=True):
    if park:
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


@step
def palette_no_match(window, out):
    """Ctrl+K: the row Enter runs is highlighted and in view as you type; with no title
    match, a highlighted "Search all chats" row carries the words into History."""
    from shell_acceptance import reset_journey_chat
    reset_journey_chat(window)
    window.resize("wide")

    def selected_in_view(frame):
        anchors = frame["anchors"]
        if "palette-selected" not in anchors or "paletteInput" not in anchors:
            return False
        _, top, _, bottom = apply_rect(anchors["palette-selected"])
        return top >= apply_rect(anchors["paletteInput"])[3] and bottom <= apply_rect(anchors["palette"])[3]

    window.ids.key("k", "Control_L")
    frame = window.wait(lambda f: f["state"]["overlay"] == "palette"
                        and ((f["anchors"].get("paletteInput") or {}).get("ax") or {}).get("focused"),
                        "Ctrl+K did not focus the palette field")
    field = frame["anchors"]["paletteInput"]
    require(field["ax"]["name"] == "Search chats, views, and actions",
            f"palette field is announced as {field['ax']['name']!r}")
    shot(window, out, "palette-open")
    # Wrap to the last row so the list scrolls, then type: the first match is the target.
    window.ids.key("Up")
    time.sleep(0.2)
    window.ids.type_ascii("e")
    frame = window.wait(selected_in_view, "the row Enter runs is not highlighted in view after typing")
    shot(window, out, "palette-typed", park=False)
    window.ids.key("BackSpace")
    window.ids.type_ascii("flip")
    window.wait(selected_in_view, "no highlighted row for 'flip'")
    shot(window, out, "palette-typed-flip", park=False)
    flipped = window.read()["state"]["flipped"]
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["overlay"] is None and f["state"]["flipped"] != flipped,
                "Enter did not run the highlighted Flip layout row")
    window.click("flip")
    window.state(flipped=flipped)
    # Nothing matches a title: one highlighted way on, and Enter takes it.
    window.ids.key("k", "Control_L")
    window.state(overlay="palette")
    window.ids.type_ascii("synthetic-001")
    frame = window.wait(lambda f: "palette-search-history" in f["anchors"] and selected_in_view(f),
                        "no highlighted Search all chats row for an unmatched query")
    require(apply_rect(frame["anchors"]["palette-selected"]) == apply_rect(frame["anchors"]["palette-search-history"]),
            "the highlight is not on Search all chats")
    shot(window, out, "palette-no-match", park=False)
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["overlay"] == "history" and "stored:synthetic-001" in f["anchors"],
                "History did not search for the palette's words")
    shot(window, out, "palette-history-search")
    window.ids.key("Escape")
    window.ready()
    # The same row by mouse.
    window.ids.key("k", "Control_L")
    window.state(overlay="palette")
    window.ids.type_ascii("synthetic-001")
    window.click("palette-search-history")
    window.wait(lambda f: f["state"]["overlay"] == "history" and "stored:synthetic-001" in f["anchors"],
                "clicking Search all chats did not open History")
    window.ids.key("Escape")
    window.ready()
    # A phrase found only in the stored assistant reply also returns the chat.
    window.ids.key("k", "Control_L")
    window.state(overlay="palette")
    window.ids.type_ascii("brass sundial")
    window.wait(lambda f: "palette-search-history" in f["anchors"] and selected_in_view(f),
                "no highlighted History route for a phrase from a reply")
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["overlay"] == "history" and "stored:synthetic-001" in f["anchors"],
                "History did not return the chat by its reply text")
    shot(window, out, "palette-history-message-search")
    window.ids.key("Escape")
    window.ready()
    (out / "r5-palette-controls.json").write_text(json.dumps({
        "paletteInput": {"ax": field["ax"], "rect": apply_rect(field)},
        "searchAllChats": apply_rect(frame["anchors"]["palette-search-history"]),
    }), encoding="utf-8")
    reset_journey_chat(window)


@step
def session_list(window, out):
    """Projects, read ink, the Active group and the row menu, with the hostile cases."""
    from shell_acceptance import reset_journey_chat
    reset_journey_chat(window)
    window.resize("wide")
    window.wait(lambda f: f["state"]["pantheon"]["supported"], "fixture did not offer pantheon-r5-v1")
    window.wait(lambda f: any(row["project"] for row in f["state"]["pantheon"]["rows"]), "no row carries a project")
    unread = visible_row(window, lambda row: row["unread"] and not row["pinned"], "no visible unread chat")
    gimme = visible_row(window, lambda row: row["id"] != unread and not row["pinned"], "no visible chat to file")
    # File a chat under Gimme from its menu: the label changes everywhere at once.
    open_menu(window, gimme)
    window.click("menu-project")
    window.wait(lambda f: f["state"]["pantheon"]["menu"]["page"] == "Projects", "project page did not open")
    shot(window, out, "row-menu-projects", settle=0.1)
    window.click("menu-project-p_gimme")
    window.wait(lambda f: {r["id"]: r for r in f["state"]["pantheon"]["rows"]}[gimme]["project"] == "Gimme",
                "the chosen project did not show at once")
    shot(window, out, "sidebar-dark")
    # Opening an unread chat marks it read (focused window, visible tile) and marks its row open.
    window.click(f"stored:{unread}")
    window.wait(lambda f: f["state"].get("session") == unread, "unread chat did not open")
    window.wait(lambda f: not {r["id"]: r for r in f["state"]["pantheon"]["rows"]}[unread]["unread"],
                "an open chat in a focused window stayed unread")
    window.ids.move(0, 0)  # a hovered row shows its actions over the mark
    frame = window.wait(lambda f: f"open-here:{unread}" in f["anchors"], "the open chat's row has no mark")
    require("group-Active" not in frame["anchors"] and "group-Pinned" not in frame["anchors"],
            "the sidebar still has an Active or Pinned group")
    shot(window, out, "sidebar-active")

    # The menu: Rename inline.
    target = gimme
    open_menu(window, target)
    shot(window, out, "row-menu")
    window.click("menu-rename")
    window.wait(lambda f: f["state"]["pantheon"]["renaming"] == target, "inline rename did not start")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("Streak badges")
    shot(window, out, "rename-inline")
    window.ids.key("Return")
    window.wait(lambda f: {r["id"]: r for r in f["state"]["pantheon"]["rows"]}[target]["title"] == "Streak badges",
                "rename did not show at once")
    window.wait(lambda f: f["state"]["pantheon"]["renaming"] is None, "rename field stayed open")
    # Hostile: an empty name keeps the old one, with a note.
    open_menu(window, target)
    window.click("menu-rename")
    window.wait(lambda f: f["state"]["pantheon"]["renaming"] == target, "second rename did not start")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.ids.key("Return")
    window.wait(lambda f: target in f["state"]["pantheon"]["notes"], "empty rename left no note")
    require(rows_by_id(window)[target]["title"] == "Streak badges", "an empty rename changed the title")
    # Hostile: a very long name is cut to the limit, not refused.
    open_menu(window, target)
    window.click("menu-rename")
    window.wait(lambda f: f["state"]["pantheon"]["renaming"] == target, "long rename did not start")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("Long " * 40)
    window.ids.key("Return")
    window.wait(lambda f: len({r["id"]: r for r in f["state"]["pantheon"]["rows"]}[target]["title"]) <= 120
                and {r["id"]: r for r in f["state"]["pantheon"]["rows"]}[target]["title"].startswith("Long Long"),
                "a long rename was not trimmed to the limit")
    shot(window, out, "rename-long")
    # Escape cancels a rename.
    open_menu(window, target)
    window.click("menu-rename")
    window.wait(lambda f: f["state"]["pantheon"]["renaming"] == target, "rename for Escape did not start")
    window.ids.key("Escape")
    window.wait(lambda f: f["state"]["pantheon"]["renaming"] is None, "Escape did not cancel the rename")

    # Change project twice quickly: the last choice wins.
    open_menu(window, target)
    window.click("menu-project")
    window.wait(lambda f: f["state"]["pantheon"]["menu"]["page"] == "Projects", "project page did not open")
    window.click("menu-project-p_fin")
    open_menu(window, target)
    window.click("menu-project")
    window.click("menu-project-none")
    time.sleep(0.6)
    require(rows_by_id(window)[target]["project"] is None, "the second quick project change did not win")
    # Pin from the menu, by keyboard: Down to Pin, Enter.
    open_menu(window, target)
    for _ in range(2):
        window.ids.key("Down")
    window.wait(lambda f: f["state"]["pantheon"]["menu"]["index"] == 2, "menu keyboard focus did not move")
    window.ids.key("Return")
    window.wait(lambda f: {r["id"]: r for r in f["state"]["pantheon"]["rows"]}[target]["pinned"],
                "Pin from the keyboard did not pin")
    # A refusing backend: the change shows, then reverts with a note on the row.
    flag("r5-refuse")
    try:
        open_menu(window, target)
        window.click("menu-project")
        window.click("menu-project-p_gimme")
        window.wait(lambda f: target in f["state"]["pantheon"]["notes"]
                    and {r["id"]: r for r in f["state"]["pantheon"]["rows"]}[target]["project"] is None,
                    "a refused project change did not revert with a note")
        shot(window, out, "refused", settle=0.1)
    finally:
        flag("r5-refuse", False)
    # Unpin again so later lanes see the list they expect.
    open_menu(window, target)
    window.click("menu-pin")
    window.wait(lambda f: not {r["id"]: r for r in f["state"]["pantheon"]["rows"]}[target]["pinned"], "Unpin failed")

    # Delete the open chat, by keyboard: End, Enter. Undo brings it back.
    open_menu(window, unread)
    window.ids.key("End")
    window.wait(lambda f: (f["state"]["pantheon"]["menu"] or {}).get("index") == 4,
                "End did not reach Delete: " + json.dumps(r5(window)["menu"]))
    window.ids.key("Return")
    try:
        window.wait(lambda f: f["state"]["pantheon"]["deleting"] == unread, "delete did not start")
    except Unavailable as error:
        frame = window.read()
        (out / "r5-debug-delete.json").write_text(json.dumps(frame), encoding="utf-8")
        raise AssertionError("delete did not start: " + json.dumps({k: frame["state"]["pantheon"][k] for k in
                             ("menu", "deleting", "notes", "renaming")}) + f" session={frame['state'].get('session')} unread={unread}") from error
    window.wait(lambda f: f["state"].get("session") != unread, "the deleted chat stayed open")
    # Undo stays in sight however far down the list is scrolled.
    from shell_acceptance import scroll_rows, sidebar_list_bounds
    scroll_rows(window, (170, 400), 20)
    frame = window.read()
    rect = apply_rect(frame["anchors"]["undo-delete"]) if "undo-delete" in frame["anchors"] else None
    require(rect and rect[1] >= apply_rect(frame["anchors"]["new-chat"])[3] and rect[3] <= sidebar_list_bounds(frame)[0],
            f"Undo is not above the scrolled chat list: {rect}")
    shot(window, out, "undo-delete", settle=0.1)
    window.click("undo-delete")
    window.wait(lambda f: f["state"]["pantheon"]["deleting"] is None and unread in
                {r["id"] for r in f["state"]["pantheon"]["rows"]}, "Undo did not restore the chat")
    # Delete for real: the row goes and the backend forgets it after the undo window.
    open_menu(window, unread)
    window.click("menu-delete")
    window.wait(lambda f: f["state"]["pantheon"]["deleting"] == unread, "second delete did not start")
    time.sleep(6.6)
    window.wait(lambda f: f["state"]["pantheon"]["deleting"] is None
                and unread not in {r["id"] for r in f["state"]["pantheon"]["rows"]},
                "the deleted chat came back after the undo window")
    require(unread not in r5(window)["notes"], f"delete was refused: {r5(window)['notes']}")
    reset_journey_chat(window)


@step
def row_marks(window, out):
    """Project bars, unread-only dots and the title fade under hover actions."""
    from shell_acceptance import reset_journey_chat, shell_visible_rows
    reset_journey_chat(window)
    window.resize("wide")
    window.wait(lambda f: any(row["project"] for row in f["state"]["pantheon"]["rows"]), "no row carries a project")
    visible_row(window, lambda row: row["unread"] and not row["pinned"], "no visible unread chat")
    shot(window, out, "row-marks")
    # The longest visible title, so the fade has text to run under the actions.
    frame = window.read()
    titles = {row["id"]: row["title"] for row in frame["state"]["pantheon"]["rows"]}
    shown = [name.split(":", 1)[1] for name in shell_visible_rows(frame)]
    target = max((sid for sid in shown if sid in titles), key=lambda sid: len(titles[sid]))
    left, top, _right, bottom = apply_rect(frame["anchors"][f"stored:{target}"])
    window.ids.move_in_client(window.window, round(left + 24), round((top + bottom) / 2))
    window.wait(lambda f: f"archive:{target}" in f["anchors"], "hover actions did not appear")
    shot(window, out, "row-hover-fade", settle=0.4, park=False)
    window.ids.move(0, 0)


@step
def release_channel(window, out):
    """Settings → Release channel: the app and the backend each pick Stable or Beta."""
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    scroll_to(window, "update-channel-beta", "appearance-dark")
    require(in_view(window.read(), "backend-update-channel-beta"), "the backend channel row is not in view")
    shot(window, out, "release-channel-stable")
    window.click("update-channel-beta")
    window.click("backend-update-channel-beta")
    shot(window, out, "release-channel-beta")
    window.ids.key("Escape")


@step
def text_size(window, out):
    """One app-wide text size, live: Larger from the palette, Small from Settings,
    then Default again with every measured size back where it started."""
    from shell_acceptance import reset_journey_chat, reveal_row
    reset_journey_chat(window)
    window.resize("wide")
    reveal_row(window, "stored:synthetic-096")
    window.click("stored:synthetic-096")
    window.wait(lambda f: f["state"].get("session") == "synthetic-096" and f["state"]["messages"],
                "the chat did not open")
    window.click("draft")
    window.ids.type_ascii("Text size")
    window.state(draft="Text size", textSize="Default")

    def sizes():
        frame = window.wait(lambda f: (f["anchors"].get("draft", {}).get("text") or {}).get("size")
                            and "new-chat-label" in f["anchors"], "draft text or New chat label missing")
        _, top, _, bottom = apply_rect(frame["anchors"]["new-chat-label"])
        # The one-line draft fits its box: no fractional overflow (and no scrollbar).
        _, box_top, _, box_bottom = apply_rect(frame["anchors"]["draft"])
        content = frame["anchors"]["editor-state/draft"]["text"]["contentHeight"] / 64
        require(content <= box_bottom - box_top + 0.01, f"draft content {content} overflows {box_bottom - box_top}")
        return {"draft": frame["anchors"]["draft"]["text"]["size"] / 64, "label": bottom - top}

    base = sizes()
    shot(window, out, "text-size-default")
    # Ctrl+K is Link inside a composer holding text; Ctrl+P opens the palette from anywhere.
    window.ids.key("p", "Control_L")
    window.state(overlay="palette")
    window.ids.type_ascii("text size larger")
    window.wait(lambda f: "palette-selected" in f["anchors"], "no Text size: Larger row")
    window.ids.key("Return")
    window.state(overlay=None, textSize="Larger")
    time.sleep(0.3)
    larger = sizes()
    require(abs(larger["draft"] - base["draft"] * 1.2) < 0.05, f"draft text did not scale: {base} -> {larger}")
    require(larger["label"] > base["label"], f"the sidebar label did not grow: {base} -> {larger}")
    shot(window, out, "text-size-larger")
    window.click("sidebar-settings")
    window.click("text-size-small")
    window.state(textSize="Small")
    shot(window, out, "text-size-settings")
    window.ids.key("Escape")
    window.state(overlay=None)
    time.sleep(0.3)
    small = sizes()
    require(small["draft"] < base["draft"] and small["label"] < base["label"], f"Small is not smaller: {small}")
    shot(window, out, "text-size-small")
    window.click("sidebar-settings")
    window.click("text-size-default")
    window.state(textSize="Default")
    window.ids.key("Escape")
    window.state(overlay=None)
    time.sleep(0.3)
    require(sizes() == base, f"Default did not restore the sizes: {base}")
    (out / "r5-text-size.json").write_text(json.dumps({"default": base, "larger": larger, "small": small}),
                                           encoding="utf-8")
    window.click("draft")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")
    reset_journey_chat(window)


@step
def projects_settings(window, out):
    """Settings → Projects: create (40-character name), color, instructions, delete; Helper model."""
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    scroll_to(window, "project-new", "appearance-dark")
    window.click("project-new")
    window.wait(lambda f: (f["state"]["pantheon"]["editingProject"] or "") != "", "new project editor did not open")
    name = "Quarterly planning for the north offices"  # 40 characters
    require(len(name) == 40, "test name is not 40 characters")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii(name)
    window.ids.key("Return")
    window.wait(lambda f: any(p["name"] == name and not p["id"].startswith("new-")
                              for p in f["state"]["pantheon"]["projects"]), "the new project was not saved")
    project = next(p for p in r5(window)["projects"] if p["name"] == name)
    scroll_to(window, "project-color-#f25f7a", "project-name")
    window.click("project-color-#f25f7a")
    window.wait(lambda f: any(p["name"] == name and p["color"] == "#f25f7a"
                              for p in f["state"]["pantheon"]["projects"]), "color did not change")
    scroll_to(window, "project-instructions", "project-name")
    window.click("project-instructions")
    window.ids.type_ascii("Use the staging data.")
    window.wait(lambda f: any(p["name"] == name and p["instructions"] == "Use the staging data."
                              for p in f["state"]["pantheon"]["projects"]), "instructions did not save")
    scroll_to(window, "project-delete", "project-instructions")
    shot(window, out, "settings-projects")
    window.click("project-delete")
    window.wait(lambda f: f["state"]["pantheon"]["confirmDelete"], "delete did not ask first")
    shot(window, out, "project-delete-confirm", settle=0.1)
    scroll_to(window, "project-delete-confirm", "project-name" if "project-name" in window.read()["anchors"] else "project-delete")
    window.click("project-delete-confirm")
    window.wait(lambda f: all(p["id"] != project["id"] for p in f["state"]["pantheon"]["projects"]),
                "the project was not deleted")
    scroll_to(window, "helper-mock-second-model", "project-new")
    window.click("helper-mock-second-model")
    window.wait(lambda f: (f["state"]["pantheon"]["helper"] or {}).get("model") == "second-model",
                "helper model did not change")
    shot(window, out, "settings-helper", settle=0.1)
    scroll_to(window, "helper-auto-", "helper-mock-second-model")
    window.click("helper-auto-")
    window.wait(lambda f: (f["state"]["pantheon"]["helper"] or {}).get("provider") == "auto", "helper did not reset")
    window.ids.key("Escape")
    window.ready()


@step
def auto_enhance(window, out):
    """Auto pill before and after routing, enhancement mark and the Enhanced affordance."""
    from shell_acceptance import reset_journey_chat, reveal_row
    reset_journey_chat(window)
    flag("r5-live")
    try:
        window.wait(lambda f: "enhance-mark-" + str(f["state"].get("activeTileKey", "")) in f["anchors"]
                    or any(k.startswith("enhance-mark-") for k in f["anchors"]), "no enhancement mark in the composer")
        require(not window.read()["state"]["modelPillLabel"]["routed"], "a new chat already claims a route")
        shot(window, out, "composer-auto")
        window.click("draft")
        typed = "fix the crash in the gimme app"
        window.ids.type_ascii(typed)
        window.state(draft=typed)
        window.ids.key("Return")
        window.wait(lambda f: f["state"]["modelPillLabel"]["routed"]
                    and f["state"]["modelPillLabel"]["model"] == "second-model", "Auto did not show the routed model")
        window.wait(lambda f: any(k.startswith("auto-mark-") for k in f["anchors"]), "no quiet Auto sign")
        frame = window.wait(lambda f: any(k.startswith("message-enhanced/") for k in f["anchors"])
                            and not f["state"]["running"], "no Enhanced affordance on the sent message")
        users = [text for role, text in frame["state"]["messages"] if role == "user"]
        require(users and users[-1] == typed, f"the bubble does not show what was typed: {users[-1:]}")
        sid = frame["state"]["session"]
        window.wait(lambda f: {r["id"]: r for r in f["state"]["pantheon"]["rows"]}.get(sid, {}).get("project") == "Gimme",
                    "the detected project did not reach the row")
        shot(window, out, "routed-enhanced")
        hover(window, "model-pill", settle=1.0)
        shot(window, out, "routed-tooltip", settle=0.1, park=False)
        mark = next(k for k in window.read()["anchors"] if k.startswith("message-enhanced/"))
        window.click(mark)
        window.wait(lambda f: any(k.startswith("enhanced-text/") for k in f["anchors"]), "sent text did not unfold")
        shot(window, out, "enhanced-open")
        # After a reload the affordance is still there (history carries original_text).
        reset_journey_chat(window)
        # The new chat is the list's top row, and earlier steps can leave the list scrolled down.
        reveal_row(window, f"stored:{sid}")
        window.click(f"stored:{sid}")
        window.wait(lambda f: f["state"].get("session") == sid
                    and any(k.startswith("message-enhanced/") for k in f["anchors"]),
                    "Enhanced did not survive a reload")
        # The picker's toggle turns it off (persisted) and the mark goes.
        window.click("model-pill")
        window.state(overlay="model-picker")
        window.click("enhance-prompts")
        window.wait(lambda f: not f["state"]["pantheon"]["enhance"], "enhancement toggle did not switch off")
        shot(window, out, "picker-enhance-off", settle=0.2)
        # A manual pick removes the Auto sign.
        window.click("model-option-Mock Model")
        window.wait(lambda f: f["state"]["modelPillLabel"]["manual"] == "mock-model"
                    and not any(k.startswith("auto-mark-") for k in f["anchors"]), "manual pick kept the Auto sign")
        require(not any(k.startswith("enhance-mark-") for k in window.read()["anchors"]), "enhance mark stayed while off")
        window.click("model-pill")
        window.state(overlay="model-picker")
        window.click("enhance-prompts")
        window.wait(lambda f: f["state"]["pantheon"]["enhance"], "enhancement toggle did not switch back on")
        window.ids.key("Escape")
        window.ready()
    finally:
        flag("r5-live", False)
    reset_journey_chat(window)


@step
def looks(window, out):
    """Glass, light and a narrow window with the round 5 labels."""
    from shell_acceptance import reset_journey_chat, reveal_row, set_appearance, walglass_theme
    gimme = visible_row(window, lambda row: row["project"] is not None, "no project row to show")
    reveal_row(window, f"stored:{gimme}")
    window.click(f"stored:{gimme}")
    window.wait(lambda f: f["state"].get("session") == gimme, "project chat did not open")
    walglass_theme(window, out, True)
    shot(window, out, "glass")
    set_appearance(window, "Light", False)
    shot(window, out, "light")
    set_appearance(window, "Dark", False)
    window.resize("narrow")
    shot(window, out, "narrow-dark")
    window.resize("wide")
    reset_journey_chat(window)


@step
def footer_chips(window, out):
    """Footer approvals and quota chips say what they are; the hidden sidebar's way
    back reads as a button; header buttons carry names. Sizes and names are dumped."""
    from shell_acceptance import QUOTA_CHIPS, reset_journey_chat
    reset_journey_chat(window)
    window.resize("wide")
    frame = window.wait(lambda f: "footer-approval" in f["anchors"] and all(n in f["anchors"] for n in QUOTA_CHIPS),
                        "footer chips did not paint")
    controls = {}

    def record(frame, name):
        anchor = frame["anchors"][name]
        left, top, right, bottom = apply_rect(anchor)
        controls[name] = {"ax": anchor["ax"], "size": [right - left, bottom - top]}
        return controls[name]

    approval = record(frame, "footer-approval")
    require(approval["ax"] and approval["ax"]["name"].startswith("Approvals: "),
            f"approvals chip is announced as {approval['ax']}")
    require(approval["size"][1] >= 24, f"approvals chip is {approval['size'][1]}px tall")
    strip = apply_rect(frame["anchors"]["status-bar"])
    require(strip[3] - strip[1] <= 40, "the footer grew to fit the chip")
    controls["status-bar"] = {"size": [strip[2] - strip[0], strip[3] - strip[1]]}
    hover(window, "footer-approval", settle=0.9)
    shot(window, out, "footer-approval-hover", park=False)
    for chip in QUOTA_CHIPS:
        record(frame, chip)
    hover(window, QUOTA_CHIPS[0], settle=0.9)
    shot(window, out, "footer-quota-hover", park=False)
    hover(window, QUOTA_CHIPS[1], settle=0.9)
    shot(window, out, "footer-quota-codex-hover", park=False)

    # The sidebar hidden: one clear, named way back.
    window.click("hide-sidebar")
    frame = window.wait(lambda f: "show-sidebar" in f["anchors"], "Show sidebar did not appear")
    time.sleep(0.4)
    frame = window.read()
    key = frame["state"]["navigationTabs"][0]["key"]
    for name, expected in (("show-sidebar", "Show sidebar"), (f"tile-close-{key}", "Close chat")):
        control = record(frame, name)
        require((control["ax"] or {}).get("name") == expected, f"{name} is announced as {control['ax']}")
        require(min(control["size"]) >= 24, f"{name} is only {control['size']}")
    shot(window, out, "sidebar-hidden")
    hover(window, "show-sidebar", settle=0.9)
    shot(window, out, "show-sidebar-hover", park=False)
    window.click("show-sidebar")
    window.wait(lambda f: "hide-sidebar" in f["anchors"] and "show-sidebar" not in f["anchors"],
                "Show sidebar did not bring the sidebar back")
    (out / "r5-footer-controls.json").write_text(json.dumps(controls, indent=1), encoding="utf-8")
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
    print("r5 journey starts at " + time.strftime("%H:%M:%S"), flush=True)
    focused(window, out, log, "1")


def focused(window, out, log, names):
    """PARITY_R5_ONLY=1 runs every step; a comma list runs just those."""
    FLAGS["dir"] = str(Path(log).parent)
    for name, function in STEPS.items():
        if names == "1" or name in names.split(","):
            started = time.monotonic()
            function(window, out)
            print(f"r5 {name}: {time.monotonic() - started:.1f}s", flush=True)
