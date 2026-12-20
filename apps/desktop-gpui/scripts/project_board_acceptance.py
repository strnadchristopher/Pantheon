"""Project board journey (`PARITY_PROJECT_BOARD_ONLY=1`), synthetic only.

Real XTest pointer and keys against the synthetic `projects.board.*` fixture:
the sidebar's Projects menu, keyboard focus, a new To Do item saved while
typing continues, fast switching, drag to Triage and back to To Do, the
panel's real chat and its kept draft, answering Needs You, marking a finished
Needs You result done (menu and panel), a merge refused on
a moved head and then confirmed, an outside merge, settings, the narrow
panel, the reversible slide, the workspace put back exactly, and a relaunch
that keeps unsent To Do text.
"""
import base64
import json
import os
import time

from parity_driver import apply_rect, require

BOARD_TITLE = "Gimme"


def board(frame):
    return frame["state"]["board"]


def cards(frame, status):
    return board(frame)["columns"][status]


def card(frame, title):
    for status, column in board(frame)["columns"].items():
        for item in column:
            if item["title"] == title:
                return status, item
    return None, None


def center(anchor):
    left, top, right, bottom = apply_rect(anchor)
    return (left + right) / 2, (top + bottom) / 2


def calls(log):
    path = log.with_name("project-board-calls.jsonl")
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]


def flag(log, name, on=True):
    path = log.with_name(name)
    if on:
        path.touch()
    else:
        path.unlink(missing_ok=True)


def shot(window, out, name, settle=0.3):
    time.sleep(settle)
    window.png(out / f"board-{name}.png")
    (out / f"board-{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


def visible(frame, name):
    if name not in frame["anchors"]:
        return False
    left, top, right, bottom = apply_rect(frame["anchors"][name])
    width, height = frame["viewport"]
    return left >= 0 and top >= 0 and right <= width and bottom <= height


def bring_into_view(window, name):
    for _ in range(8):
        frame = window.read()
        left = apply_rect(frame["anchors"]["project-board"])[0]
        if name in frame["anchors"]:
            start = apply_rect(frame["anchors"][name])[0]
            if visible(frame, name) and start >= left:
                return frame
            window.click("board-prev" if start < left else "board-next")
        else:
            window.click("board-next")
        time.sleep(0.12)
    raise RuntimeError(f"{name} never scrolled into view")


def drag(window, source, target, over, out=None, name=None):
    """Press a card, travel to a column, release: the real pointer path."""
    frame = window.wait(lambda f: source in f["anchors"] and target in f["anchors"],
                        f"{source} or {target} not painted")
    sx, sy = center(frame["anchors"][source])
    _, ty = center(frame["anchors"][target])
    # A panel can leave the target partially exposed. Drop inside its visible area.
    left, _, right, _ = apply_rect(frame["anchors"]["project-board"])
    x1, _, x2, _ = apply_rect(frame["anchors"][target])
    require(max(x1, left) < min(x2, right), "drop target is off the board")
    tx = (max(x1, left) + min(x2, right)) / 2
    ty = min(ty, sy + 40)  # stay over the column's upper half
    ids = window.ids
    ids.move_in_client(window.window, round(sx), round(sy))
    ids.button(True)
    try:
        for step in range(1, 11):
            ids.move_in_client(window.window, round(sx + (tx - sx) * step / 10), round(sy + (ty - sy) * step / 10))
            time.sleep(0.02)
        window.wait(lambda f: (board(f)["drag"] or {}).get("over") == over, f"the held card never reached {over}")
        require("board-ghost" in window.read()["anchors"], "no drag ghost follows the pointer")
        if out and name:
            shot(window, out, name, settle=0.1)
    finally:
        ids.button(False)
    window.wait(lambda f: board(f)["drag"] is None, "the drop did not finish")


def drag_to_composer(window, title, out, name):
    """Hold a card over the panel's chat composer and let go: its reference goes in there."""
    frame = window.wait(lambda f: f"board-card:{title}" in f["anchors"]
                        and "composer-input-surface" in f["anchors"], f"{title} or the composer not painted")
    sx, sy = center(frame["anchors"][f"board-card:{title}"])
    tx, ty = center(frame["anchors"]["composer-input-surface"])
    ids = window.ids
    ids.move_in_client(window.window, round(sx), round(sy))
    ids.button(True)
    try:
        for step in range(1, 13):
            ids.move_in_client(window.window, round(sx + (tx - sx) * step / 12), round(sy + (ty - sy) * step / 12))
            time.sleep(0.02)
        window.wait(lambda f: (board(f)["drag"] or {}).get("composer") is not None
                    and "composer-card-drop" in f["anchors"] and "board-ghost-chip" in f["anchors"],
                    "the composer did not light up under the held card")
        require(board(window.read())["drag"]["over"] is None, "a lane took the drop meant for the composer")
        shot(window, out, name, settle=0.1)
    finally:
        ids.button(False)
    window.wait(lambda f: board(f)["drag"] is None, "the drop did not finish")


def check_drag_reference(window, out, log):
    """Cards dragged onto the panel's chat: a To Do card drops `@card:<id>`, a card with a
    thread drops that thread's `@session:` reference. Nothing moves on the board."""
    frame = window.read()
    left = apply_rect(frame["anchors"]["board-panel"])[0]

    def exposed(f, item):
        name = f"board-card:{item['title']}"
        return name in f["anchors"] and visible(f, name) and apply_rect(f["anchors"][name])[2] < left

    todo = next((item for item in cards(frame, "todo") if exposed(frame, item)), None)
    require(todo, "no exposed To Do card beside the panel")
    acts = len(calls(log))
    drag_to_composer(window, todo["title"], out, "drag-to-composer")
    window.wait(lambda f: any(chip["name"] == todo["title"] for chip in f["state"]["composerAttachments"]),
                "the To Do card did not become a named chip")
    # Scroll the lanes until a card with a thread shows beside the panel.
    threaded = lane = None
    scrolled = 0
    for _ in range(8):
        frame = window.read()
        threaded, lane = next(((item, status) for status, column in board(frame)["columns"].items()
                               for item in column if item["session"] and exposed(frame, item)), (None, None))
        if threaded or "board-next" not in frame["anchors"]:
            break
        window.click("board-next")
        scrolled += 1
        time.sleep(0.25)
    require(threaded, "no exposed threaded card beside the panel")
    drag_to_composer(window, threaded["title"], out, "drag-thread-to-composer")
    frame = window.wait(lambda f: any(chip["name"] == threaded["title"] for chip in f["state"]["composerAttachments"]),
                        "the thread did not become a named chip")
    require(card(frame, todo["title"])[0] == "todo" and card(frame, threaded["title"])[0] == lane,
            "dropping on the composer moved a card")
    require(not [c for c in calls(log)[acts:] if c["method"] == "projects.board.act"], "a composer drop acted on the board")
    shot(window, out, "composer-references")
    # Later steps expect the lanes where they were.
    for _ in range(scrolled):
        window.click("board-prev")
        time.sleep(0.25)
    for chip in frame["state"]["composerAttachments"]:
        window.click(f"composer-attachment-remove/{chip['tile']}-{chip['id']}")
    window.wait(lambda f: not f["state"]["composerAttachments"], "the reference chips did not clear")


def check_card_travel(window, out, log):
    """A card the gateway moves (an outside merge) slides from its lane to Done instead of
    popping: held part-way, it is drawn between the two."""
    title = "Choose the icon set"
    # Focus is in the merged card's panel: close it the way a pointer user would.
    if board(window.read())["panel"] is not None:
        window.click("board-panel-close")
        window.wait(lambda f: board(f)["panel"] is None and board(f)["panelProgress"] == 0,
                    "the panel did not close before the outside merge")
    bring_into_view(window, f"board-card:{title}")
    frame = window.read()
    start = center(frame["anchors"][f"board-card:{title}"])
    card_id = card(frame, title)[1]["id"]
    hold = window.observe.with_suffix(".board-card-animation-hold")
    hold.write_text("90", encoding="utf-8")
    try:
        flag(log, "board-external-merge")
        frame = window.wait(lambda f: card(f, title)[0] == "done"
                            and card_id in board(f)["cardMotion"]["flights"], "the moved card did not travel")
        time.sleep(0.2)
        frame = window.read()
        mid = center(frame["anchors"][f"board-card:{title}"])
        shot(window, out, "card-travel", settle=0)
    finally:
        hold.unlink(missing_ok=True)
    frame = window.wait(lambda f: not board(f)["cardMotion"]["moving"], "the card never arrived")
    end = center(frame["anchors"][f"board-card:{title}"])
    # Across lanes or down one: measured along the way it travels.
    axis = 0 if abs(end[0] - start[0]) >= abs(end[1] - start[1]) else 1
    require(abs(end[axis] - start[axis]) > 8, f"the merge did not move the card: {start} {end}")
    require(min(start[axis], end[axis]) + 4 < mid[axis] < max(start[axis], end[axis]) - 4,
            f"the card was not drawn between its lanes mid-move: {start} {mid} {end}")
    shot(window, out, "card-arrived")


def close_panel(window):
    """Escape closes the panel, so the columns have the board's whole width."""
    if board(window.read())["panel"] is not None:
        window.ids.key("Escape")
        window.wait(lambda f: board(f)["panel"] is None and board(f)["panelProgress"] == 0,
                    "Escape did not close the panel")


def scroll_into_sheet(window, name, over):
    for _ in range(40):
        frame = window.read()
        if name in frame["anchors"] and visible(frame, name) \
                and apply_rect(frame["anchors"][name])[3] <= frame["viewport"][1] * 0.84:
            return
        # The header and the global switch can scroll out of the sheet.
        # Keep the wheel on the middle of the scrollable content instead.
        x, _ = center(frame["anchors"][over])
        window.ids.move_in_client(window.window, round(x), frame["viewport"][1] // 2)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.05)
    raise RuntimeError(f"{name} never scrolled into Settings")


def wheel(window, x, y, clicks, shift=False):
    """Real X11 wheel notches (5 = down); Shift held makes them horizontal."""
    ids = window.ids
    shift_key = ids.lib.XKeysymToKeycode(ids.display, ids.lib.XStringToKeysym(b"Shift_L"))
    ids.move_in_client(window.window, round(x), round(y))
    if shift:
        ids.xtest.XTestFakeKeyEvent(ids.display, shift_key, True, 0)
    try:
        for _ in range(clicks):
            ids.xtest.XTestFakeButtonEvent(ids.display, 5, True, 0)
            ids.xtest.XTestFakeButtonEvent(ids.display, 5, False, 0)
            ids.lib.XFlush(ids.display)
            time.sleep(0.04)
    finally:
        if shift:
            ids.xtest.XTestFakeKeyEvent(ids.display, shift_key, False, 0)
            ids.lib.XFlush(ids.display)
    time.sleep(0.2)


def check_wheel_axes(window):
    """The wheel scrolls a column down and never pans the board; Shift+wheel pans it."""
    frame = bring_into_view(window, "board-column:todo")  # start at the left edge
    left, top, right, bottom = apply_rect(frame["anchors"]["project-board"])
    last = apply_rect(frame["anchors"]["board-column:done"])
    require(last[2] > right, "the narrow board does not overflow, so the wheel check proves nothing")
    start = apply_rect(frame["anchors"]["board-column:todo"])[0]
    x = left + 60
    y = (top + bottom) / 2
    wheel(window, x, y, 6)
    after = apply_rect(window.read()["anchors"]["board-column:todo"])[0]
    require(after == start, f"the plain wheel panned the board sideways: {start} -> {after}")
    wheel(window, x, y, 6, shift=True)
    frame = window.wait(lambda f: apply_rect(f["anchors"]["board-column:todo"])[0] < start,
                        "Shift+wheel did not pan the board sideways")
    require(board(frame)["panel"] is None, "Shift+wheel opened a card")


def type_into_board_body(window, text):
    window.wait(lambda f: (board(f)["panel"] or {}).get("bodyFocused"), "the To Do text is not focused")
    window.ids.type_ascii(text)


def check_navigation_with_board_tile(window):
    from shell_acceptance import reset_journey_chat

    reset_journey_chat(window)
    initial = window.state(tabs=1, session=None, draft="", home=False)
    original = initial["state"]["navigationTabs"][0]["key"]
    window.click(f"projects-menu-item:{BOARD_TITLE}")
    window.wait(lambda f: board(f)["settled"] and board(f)["loaded"], "the board did not reopen")
    bring_into_view(window, "board-card:Set up CI")
    window.click("board-card:Set up CI")
    frame = window.wait(lambda f: board(f)["panelProgress"] == 1
                        and (board(f)["panel"] or {}).get("ownTile")
                        and f["state"]["session"] == "board-ci", "the board chat did not open in its own tile")
    owner = board(frame)["boardTile"]
    # Attachments keep the board's working tile live after the panel closes.
    attachment = window.observe.parent / "board-navigation.txt"
    attachment.write_text("Keep this board attachment", encoding="utf-8")
    manifest = attachment.with_name("composer-files.json")
    manifest.write_text(json.dumps([str(attachment)]), encoding="utf-8")
    window.click("composer-attach")
    window.wait(lambda f: len(f["state"]["composerAttachments"]) == 1, "the board attachment did not appear")
    window.click("board-close")
    window.wait(lambda f: not board(f)["open"] and board(f)["progress"] == 0, "the board did not close")
    # Recreate the placeholder so the retained board tile precedes it in tabs.
    window.ids.key("w", "Control_L", "Alt_L")
    frame = window.wait(lambda f: len(f["state"]["navigationTabs"]) == 2
                        and f["state"]["navigationTabs"][0]["key"] == owner
                        and f["state"]["navigationTabs"][1]["key"] != original,
                        "the board tile did not precede the new placeholder")
    placeholder = frame["state"]["navigationTabs"][1]["key"]
    # Board chats are the newest rows: scroll the list until an ordinary chat shows.
    for _ in range(8):
        _, top, _, bottom = apply_rect(frame["anchors"]["sidebar"])
        head = frame["anchors"].get("sidebar-search")
        top = apply_rect(head)[3] + 6 if head else top + 150
        visible = [name for name, anchor in frame["anchors"].items()
                   if name.startswith("stored:") and not name.startswith("stored:board-")
                   and apply_rect(anchor)[1] >= top
                   and apply_rect(anchor)[3] <= bottom - 4]
        if visible:
            break
        left, _, right, _ = apply_rect(frame["anchors"]["sidebar"])
        window.ids.move_in_client(window.window, round((left + right) / 2), round(bottom - 120))
        for _ in range(3):
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, True, 0)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.3)
        frame = window.read()
    require(visible, "no ordinary stored session is visible in the sidebar")
    destination = visible[0]
    window.click(destination, from_edge=(18, 18))
    after = window.state(session=destination.removeprefix("stored:"), refreshing=False)
    tabs = {tab["key"]: tab for tab in after["state"]["navigationTabs"]}
    require(placeholder not in tabs and board(after)["layoutTiles"] == 1,
            "the board's retained tile blocked replacement of the empty workspace tab")
    require(owner in tabs and tabs[owner]["attachments"] == 1, "navigation lost the board's working tile")


def check_dates_and_dismiss(window, out, log):
    """Run with the merged card's panel open."""
    # Dates: a card shows how long it has sat in its column; the panel spells it out.
    frame = window.read()
    ci = card(frame, "Set up CI")[1]
    require(ci["age"] == "3d" and ci["dates"] == "Created 4 days ago · Done 3 days ago",
            f"the seeded Done card does not show its dates: {ci}")
    require(f"board-card-age:{ci['id']}" in frame["anchors"], "the card age is not drawn")
    merged = card(frame, "Add dark theme tokens")[1]
    require(merged["age"] in ("now", "1m"), f"a just-merged card is not fresh: {merged}")
    window.wait(lambda f: "board-panel-dates" in f["anchors"], "the panel does not show the card's dates")
    shot(window, out, "dates")
    # Dismiss: Done work leaves the board (the chat is kept), and the panel closes with it.
    window.wait(lambda f: "board-action:dismiss" in f["anchors"], "Done work offers no Dismiss")
    bring_into_view(window, "board-action:dismiss")
    window.click("board-action:dismiss")
    window.wait(lambda f: card(f, "Add dark theme tokens")[0] is None and board(f)["panel"] is None,
                "Dismiss did not take the card off the board")
    require(any(c["method"] == "projects.board.act" and c["params"]["action"] == "dismiss" for c in calls(log)),
            "Dismiss never reached the gateway")
    require("board-clear-done" in window.read()["anchors"], "the Done column offers no Clear")
    shot(window, out, "dismissed")


def check_mark_done(window, out, log):
    """A finished result waits in Needs You; the person marks it done from its menu or panel."""
    research = "Research icon licensing"
    close_panel(window)
    bring_into_view(window, f"board-card:{research}")
    require(card(window.read(), research)[0] == "needs_you", "the finished result is not waiting in Needs You")
    window.right_click(f"board-card:{research}")
    window.wait(lambda f: "board-card-complete" in f["anchors"] and "board-card-delete" not in f["anchors"],
                "a Needs You card's menu offers no Mark done")
    shot(window, out, "card-menu-mark-done")
    window.ids.key("Escape")
    window.wait(lambda f: "board-card-complete" not in f["anchors"], "Escape did not close the card menu")
    window.click(f"board-card:{research}")
    frame = window.wait(lambda f: (board(f)["panel"] or {}).get("card") == card(f, research)[1]["id"]
                        and "board-action:mark-done" in f["anchors"], "the Needs You panel offers no Mark done")
    require("board-action:retry" in frame["anchors"] and "board-action:stop" in frame["anchors"],
            "Mark done is not beside the card's other actions")
    shot(window, out, "needs-you-mark-done")
    window.click("board-action:mark-done")
    window.wait(lambda f: card(f, research)[0] == "done", "Mark done did not move the card to Done")
    require(any(c["method"] == "projects.board.act" and c["params"]["action"] == "complete"
                and c["params"]["id"] == card(window.read(), research)[1]["id"] for c in calls(log)),
            "Mark done never reached the gateway")
    time.sleep(1.0)
    require(card(window.read(), research)[0] == "done", "a later read moved the marked-done card back")
    shot(window, out, "marked-done")
    # The pointer is on the panel: close it the way a pointer user would.
    window.click("board-panel-close")
    window.wait(lambda f: board(f)["panel"] is None and board(f)["panelProgress"] == 0,
                "the panel did not close after Mark done")


def check_session_controls(window, out, session):
    """A board chat is a tile: the composer's next-prompt guess, its context meter and the
    command list work there as in any chat."""
    frame = window.wait(lambda f: f["state"]["session"] == session and not f["state"]["running"]
                        and (f["state"].get("nextPrompt") or {}).get("suggestion") == "Ship the synthetic notes"
                        and f["state"]["draft"] == "", "the board chat got no next-prompt guess after its reply")
    require((board(frame)["panel"] or {}).get("session") == session, "the guess is not in the board's panel")
    window.wait(lambda f: "composer-context" in f["anchors"], "the board chat's composer has no context meter")
    window.click("composer-context")
    frame = window.wait(lambda f: "context-popover" in f["anchors"]
                        and (f["state"].get("contextUse") or {}).get("amount"), "the board chat's meter shows no reading")
    left, top, right, _bottom = apply_rect(frame["anchors"]["context-popover"])
    width, _height = frame["viewport"]
    require(left >= 0 and right <= width and top >= 0, "the meter's popover leaves the window")
    shot(window, out, "chat-controls")
    window.click("composer-context")
    window.wait(lambda f: "context-popover" not in f["anchors"], "the meter did not close its popover")
    window.click("draft")
    window.ids.type_ascii("/sta")
    window.wait(lambda f: "composer-slash-popover" in f["anchors"], "the board chat's composer lists no commands")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.wait(lambda f: f["state"]["draft"] == "", "the command text did not clear")


def check_unread(window, out, log):
    """Work the agent finished is unread: a dot on its card, on the project's row and on the
    Projects heading. Opening the card reads it; so does opening its chat from the sidebar."""
    close_panel(window)
    finished = ("Fix the login timeout", "Tune the cache")
    require(not board(window.read())["unreadTotal"], "unread before anything finished")
    log.with_name("board-finish").write_text(json.dumps(finished), encoding="utf-8")
    frame = window.wait(lambda f: all(card(f, t)[0] == "needs_you" and card(f, t)[1]["unread"] for t in finished)
                        and board(f)["unreadTotal"] == 2 and "projects-unread" in f["anchors"]
                        and f"projects-menu-unread:{BOARD_TITLE}" in f["anchors"],
                        "finished work was not marked unread on the card, the project and the heading")
    require("projects-menu-unread:Finances" not in frame["anchors"], "another project shows this board's news")
    bring_into_view(window, "board-card:Tune the cache")
    shot(window, out, "unread")
    # Opening the card on the board reads it; the other stays news.
    window.click("board-card:Tune the cache")
    window.wait(lambda f: not card(f, "Tune the cache")[1]["unread"] and board(f)["unreadTotal"] == 1
                and "projects-unread" in f["anchors"], "opening the card did not read only that card")
    close_panel(window)
    # Opening the other card's chat from the sidebar reads it too (the board steps aside).
    login = card(window.read(), "Fix the login timeout")[1]["session"]
    from shell_acceptance import reveal_row
    reveal_row(window, f"stored:{login}")
    window.click(f"stored:{login}")
    frame = window.wait(lambda f: f["state"]["session"] == login and board(f)["unreadTotal"] == 0
                        and "projects-unread" not in f["anchors"]
                        and f"projects-menu-unread:{BOARD_TITLE}" not in f["anchors"],
                        "opening the chat from the sidebar did not read its card")
    shot(window, out, "unread-read")
    window.click(f"projects-menu-item:{BOARD_TITLE}")
    window.wait(lambda f: board(f)["open"] and board(f)["settled"] and board(f)["loaded"],
                "the board did not reopen")
    require(not card(window.read(), "Fix the login timeout")[1]["unread"], "a later read brought the news back")


def check_clear_done(window, out):
    """Clear empties Done in one press; a fresh read keeps it empty."""
    if not board(window.read())["open"]:
        window.click(f"projects-menu-item:{BOARD_TITLE}")
    window.wait(lambda f: board(f)["settled"] and board(f)["loaded"] and cards(f, "done")
               and "board-clear-done" in f["anchors"], "the board did not reopen with Done work")
    bring_into_view(window, "board-clear-done")
    window.click("board-clear-done")
    window.wait(lambda f: not cards(f, "done") and "board-clear-done" not in f["anchors"],
               "Clear did not empty the Done column")
    time.sleep(1.5)
    require(not cards(window.read(), "done"), "cleared Done work came back on the next read")
    shot(window, out, "cleared")


def check_board_settings(window, out):
    # Settings: the global default and this project's override and repository.
    window.click("board-settings")
    window.wait(lambda f: f["state"]["overlay"] == "appearance" and "setting-open-prs" in f["anchors"]
                and isinstance(board(f)["global"], dict) and "project-repo" in f["anchors"]
                and (board(f)["fields"] or {}).get("filled"), "the board settings did not load")
    require(board(window.read())["fields"]["repo"] == "acme/gimme", "the repository field is not the project's")
    scroll_into_sheet(window, "setting-open-prs", "setting-open-prs")
    window.click("setting-open-prs")
    window.wait(lambda f: board(f)["global"].get("openPrs") is False, "Open pull requests did not turn off")
    window.click("setting-open-prs")
    window.wait(lambda f: board(f)["global"].get("openPrs") is True, "Open pull requests did not turn on")
    window.wait(lambda f: board(f)["global"].get("openPrs") is True and "project-pr-mode-off" in f["anchors"],
                "the project controls did not return")
    scroll_into_sheet(window, "project-pr-mode-off", "setting-open-prs")
    time.sleep(0.25)  # let the settings sheet finish scrolling before the click
    window.click("project-pr-mode-off")
    window.wait(lambda f: board(f)["projectSettings"]["p_gimme"].get("prMode") == "off", "the override did not save")
    shot(window, out, "settings")
    window.click("project-pr-mode-default")
    window.wait(lambda f: board(f)["projectSettings"]["p_gimme"].get("prMode") == "inherit", "Default did not save")
    window.click("project-base-branch")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("release")
    window.ids.key("Return")
    window.wait(lambda f: board(f)["projectSettings"]["p_gimme"].get("baseBranch") == "release",
                "the base branch did not save")
    # The quick check is one line of text for the agent: it saves, and a second line is refused.
    scroll_into_sheet(window, "project-quick-check", "setting-open-prs")
    time.sleep(0.25)  # let the settings sheet finish scrolling before the click
    window.click("project-quick-check")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("just lint")
    window.ids.key("Return")
    window.wait(lambda f: board(f)["projectSettings"]["p_gimme"].get("quickCheck") == "just lint",
                "the quick check did not save")
    require(board(window.read())["fields"]["quickCheck"] == "just lint", "the quick check field lost its text")
    shot(window, out, "settings-quick-check")
    window.ids.key("Escape")
    window.wait(lambda f: f["state"]["overlay"] is None and board(f)["open"], "Settings did not return to the board")


def open_board_and_check_merge_confirmation(window, out, log):
    window.resize("wide")
    # The workspace as the person left it: a chat with unsent words in a second tile.
    frame = window.wait(lambda f: any(k.startswith("stored:") and visible(f, k) for k in f["anchors"]),
                        "no chat in the visible sidebar")
    initial = next(k for k in frame["anchors"] if k.startswith("stored:") and visible(frame, k))
    window.click(initial, from_edge=(18, 18))
    previous = window.state(session=initial.removeprefix("stored:"), refreshing=False)["state"]["tabs"]
    window.ids.key("Return", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["tabs"] == previous + 1 and f["state"]["session"] is None,
                "an additional tile did not open")
    window.click("draft")
    window.ids.type_ascii("workspace words")
    before = window.state(draft="workspace words")["state"]
    baseline = {key: before[key] for key in ("tabs", "activeTile", "layout", "session", "draft")}

    # Projects menu -> board slides over the sessions without touching them.
    window.click("projects-menu")
    window.wait(lambda f: f"projects-menu-item:{BOARD_TITLE}" in f["anchors"], "the Projects menu did not expand")
    window.click(f"projects-menu-item:{BOARD_TITLE}")
    frame = window.wait(lambda f: board(f)["open"] and board(f)["settled"] and board(f)["loaded"]
                        and len(cards(f, "todo")) >= 2, "the board did not open and load")
    require(board(frame)["layoutTiles"] == baseline["tabs"], "the board changed the workspace's tiles")
    require(all(cards(frame, status) for status in ("running", "needs_you", "pr_open", "done")),
            "the seeded columns are not all painted")
    # PR Open shares Done's lane: five lanes, the open pull request first in Done, still marked
    # and still offering Merge (behind its confirmation), with Merge all in the lane's header.
    require("board-column:pr_open" not in frame["anchors"] and "board-column:done" in frame["anchors"],
            "PR Open is still a separate column")
    require(all(item["lane"] == "done" for item in cards(frame, "pr_open")), "an open PR is not in Done's lane")
    pr_card = cards(frame, "pr_open")[0]
    require(f"board-card-merge:{pr_card['id']}" in frame["anchors"], "the PR card offers no Merge")
    require("board-merge-all" in frame["anchors"], "Done's lane offers no Merge all")
    # In Progress shows the model and, under it, the chat's latest step when the gateway reports one.
    login = card(frame, "Fix the login timeout")[1]
    require(login["model"] and login["activity"] == "terminal · cargo test -p auth"
            and f"board-card-step:{login['id']}" in frame["anchors"], "In Progress shows no latest step")
    # A silence marker stored before the gateway stripped it never shows under a title.
    require(card(frame, "Nightly dependency check")[1]["detail"].startswith("[SILENT]"), "the fixture lost its marker")
    for column in board(frame)["columns"].values():
        for item in column:
            require("[" not in (item["shownDetail"] or "").upper()[:12], f"a marker reached a card: {item['shownDetail']}")
    # Done is the last lane: at this width it starts beside the visible ones.
    bring_into_view(window, "board-merge-all")
    window.click("board-merge-all")
    frame = window.wait(lambda f: (board(f).get("mergeAll") or {}).get("queued", 0) >= 1
                        and "board-merge-all-confirm" in f["anchors"], "Merge all did not list what it merges")
    require(not any(c["method"] == "projects.board.act" and c["params"]["action"] == "merge" for c in calls(log)),
            "Merge all merged before it was confirmed")
    shot(window, out, "merge-all-confirm")
    window.click("board-merge-all-cancel")
    window.wait(lambda f: board(f).get("mergeAll") is None, "Cancel did not drop Merge all")
    shot(window, out, "wide")

    return baseline, frame


def check_card_start(window, out, log):
    """A To Do card's own Start sends it to Triage without opening it; the card is then removed."""
    quick = "Tidy the changelog"
    window.click("board-composer")
    window.ids.type_ascii(quick)
    window.wait(lambda f: board(f)["composer"]["text"] == quick, "the composer did not take the second task")
    window.ids.key("Return")
    frame = window.wait(lambda f: card(f, quick)[0] == "todo" and card(f, quick)[1] is not None
                        and not card(f, quick)[1]["saving"], "the second task did not reach To Do")
    quick_id = card(frame, quick)[1]["id"]
    bring_into_view(window, f"board-card-start:{quick_id}")
    window.wait(lambda f: visible(f, f"board-card-start:{quick_id}"), "the To Do card offers no Start of its own")
    shot(window, out, "todo-card-start")
    flag(log, "board-triage-hold")
    try:
        window.click(f"board-card-start:{quick_id}")
        window.wait(lambda f: card(f, quick)[0] == "triage" and card(f, quick)[1]["pending"] is None,
                    "the card's Start did not put it in Triage")
        require(board(window.read())["panel"] is None, "the card's Start opened the card")
        require(any(c["method"] == "projects.board.act" and c["params"]["action"] == "triage"
                    and c["params"]["id"] == quick_id for c in calls(log)), "the card's Start sent no triage")
        require(f"board-card-start:{quick_id}" not in window.read()["anchors"], "a Triage card still offers Start")
        bring_into_view(window, "board-column:todo")
        drag(window, f"board-card:{quick}", "board-column:todo", "todo")
        window.wait(lambda f: card(f, quick)[0] == "todo" and card(f, quick)[1]["pending"] is None,
                    "the started card did not return to To Do")
    finally:
        flag(log, "board-triage-hold", False)
    window.right_click(f"board-card:{quick}")
    window.click("board-card-delete")
    window.wait(lambda f: card(f, quick)[1] is None, "the second task is still on the board")


def check_show_sidebar(window, out):
    """The board covers the chat headers' Show sidebar button, so it carries its own."""
    frame = window.read()
    require("board-show-sidebar" not in frame["anchors"], "Show sidebar is offered while the sidebar is open")
    window.ids.key("d", "Control_L")
    window.wait(lambda f: board(f)["open"] and board(f)["settled"] and visible(f, "board-show-sidebar")
                and apply_rect(f["anchors"]["project-board"])[0] < 1,
                "the board did not offer Show sidebar once the sidebar closed")
    shot(window, out, "sidebar-hidden")
    window.click("board-show-sidebar")
    window.wait(lambda f: board(f)["open"] and "board-show-sidebar" not in f["anchors"]
                and apply_rect(f["anchors"]["project-board"])[0] > 100,
                "Show sidebar on the board did not bring the sidebar back")
    shot(window, out, "sidebar-shown")


def check_keyboard(window):
    """Keyboard: Tab reaches a card, Enter opens it, Escape closes the panel and keeps focus there."""
    for _ in range(16):
        window.ids.key("Tab")
        time.sleep(0.05)
        focused = [item for column in board(window.read())["columns"].values() for item in column if item["focused"]]
        if focused:
            break
    else:
        raise RuntimeError("Tab never reached a card")
    window.ids.key("Return")
    window.wait(lambda f: (board(f)["panel"] or {}).get("card") == focused[0]["id"], "Enter did not open the card")
    window.ids.key("Escape")
    window.wait(lambda f: board(f)["panel"] is None and card(f, focused[0]["title"])[1]["focused"],
                "Escape did not close the panel back onto its card")


def check_todo_editing(window, out, log):
    """Editing To Do text: Shift+Enter writes a line (plain Enter starts the task); nothing is sent to any
    chat."""
    bring_into_view(window, "board-card:Plan the onboarding tour")
    window.click("board-card:Plan the onboarding tour")
    window.wait(lambda f: (board(f)["panel"] or {}).get("body") == "Plan the onboarding tour", "the To Do card did not open")
    type_into_board_body(window, " with screenshots")
    messages = len(window.read()["state"]["messages"])
    starts = sum(c["method"] == "projects.board.act" for c in calls(log))
    window.ids.key("Return", "Shift_L")
    window.wait(lambda f: (board(f)["panel"] or {}).get("body", "").endswith("\n"), "Shift+Enter did not add a line")
    require(len(window.read()["state"]["messages"]) == messages, "Shift+Enter in To Do text sent a message")
    require(sum(c["method"] == "projects.board.act" for c in calls(log)) == starts, "Shift+Enter started the task")
    window.ids.key("BackSpace")
    window.wait(lambda f: card(f, "Plan the onboarding tour with screenshots")[1] is not None
                and not card(f, "Plan the onboarding tour with screenshots")[1]["saving"],
                "the To Do text was not saved")
    shot(window, out, "todo-panel")
    close_panel(window)


def reference_journey(window, out, log):
    """Start with an existing threaded card to prove the drop gesture on its own."""
    window.click("projects-menu")
    window.click(f"projects-menu-item:{BOARD_TITLE}")
    window.wait(lambda f: board(f)["settled"] and board(f)["loaded"], "the project board did not load")
    bring_into_view(window, "board-card:Fix the login timeout")
    window.click("board-card:Fix the login timeout")
    window.wait(lambda f: board(f)["panelProgress"] == 1 and f["state"]["session"] == "board-login",
                "the board thread did not open")
    check_drag_reference(window, out, log)
    print("Board card reference acceptance passed", flush=True)


def journey(window, out, log):
    if os.environ.get("PARITY_CARD_REFS_ONLY") == "1":
        reference_journey(window, out, log)
        return
    baseline, frame = open_board_and_check_merge_confirmation(window, out, log)
    check_show_sidebar(window, out)
    check_keyboard(window)
    check_todo_editing(window, out, log)
    check_card_start(window, out, log)

    # The composer: pick a model, type, Enter. The words become one new To Do
    # task (nothing runs); Start then sends it to Triage with that model.
    require("board-new" not in window.read()["anchors"], "the old New task button is still there")
    window.click("board-composer-model")
    frame = window.wait(lambda f: board(f)["composer"]["menu"] and any(
        a.startswith("board-composer-option:") and a != "board-composer-option:Auto" for a in f["anchors"]),
        "the composer's model menu did not list models")
    shot(window, out, "composer-models")
    option = next(a for a in frame["anchors"]
                  if a.startswith("board-composer-option:") and a != "board-composer-option:Auto")
    window.click(option)
    frame = window.wait(lambda f: not board(f)["composer"]["menu"] and board(f)["composer"]["model"]
                        and board(f)["composer"]["focused"], "picking a model did not stick")
    picked = board(frame)["composer"]
    flag(log, "board-run-hold")
    title = "Draft the launch email now!"
    window.ids.type_ascii("Draft the launch email now")
    window.ids.key("1", "Shift_L")
    window.wait(lambda f: board(f)["composer"]["text"] == title, "the composer did not take the words")
    # Files ride along with the task, as in a session composer.
    brief = window.observe.parent / "launch-brief.txt"
    brief.write_text("Synthetic launch brief", encoding="utf-8")
    brief.with_name("composer-files.json").write_text(json.dumps([str(brief)]), encoding="utf-8")
    require("board-composer-attach" in window.read()["anchors"], "the board composer has no attach button")
    window.click("board-composer-attach")
    window.wait(lambda f: [(x["name"], x["ready"]) for x in board(f)["composer"]["files"]] == [("launch-brief.txt", True)],
                "the picked file did not join the board composer")
    shot(window, out, "composer")
    triage_before = sum(c["method"] == "projects.board.act" and c["params"]["action"] == "triage"
                        for c in calls(log))
    window.ids.key("Return")
    window.wait(lambda f: card(f, title)[0] == "todo" and card(f, title)[1] is not None
                and not card(f, title)[1]["saving"] and board(f)["composer"]["text"] == "",
                "sending did not add the task to To Do")
    saves = [c["params"] for c in calls(log) if c["method"] == "projects.board.save"
             and c["params"]["body"] == title]
    require(len(saves) == 1 and "revision" not in saves[0], f"the task was not created exactly once: {saves}")
    require(sum(c["method"] == "projects.board.act" and c["params"]["action"] == "triage"
                for c in calls(log)) == triage_before, "the composer started the task instead of filing it")
    window.wait(lambda f: card(f, title)[1]["attachments"] == ["launch-brief.txt"]
                and not board(f)["composer"]["files"], "the task's file did not reach its To Do card")
    attaches = [c["params"] for c in calls(log) if c["method"] == "projects.board.attach"]
    require(len(attaches) == 1 and attaches[0]["name"] == "launch-brief.txt"
            and base64.b64decode(attaches[0]["content_base64"]) == b"Synthetic launch brief",
            f"the file was not uploaded exactly once: {[a.get('name') for a in attaches]}")
    shot(window, out, "composer-todo")
    # Start is the person's explicit step.
    bring_into_view(window, f"board-card:{title}")
    window.click(f"board-card:{title}")
    window.wait(lambda f: "board-card-file:launch-brief.txt" in f["anchors"],
                "the To Do card's panel does not list its file")
    shot(window, out, "todo-files")
    window.wait(lambda f: "board-action:start" in f["anchors"] and board(f)["panelProgress"] == 1
                and visible(f, "board-action:start"), "the new To Do card offers no Start")
    window.click("board-action:start")
    window.wait(lambda f: card(f, title)[0] in ("triage", "running"), "Start did not put the task in Triage")
    acts = [c["params"] for c in calls(log) if c["method"] == "projects.board.act" and c["params"]["action"] == "triage"]
    require(acts and (acts[-1].get("model"), acts[-1].get("provider")) == (picked["model"], picked["provider"]),
            f"triage did not carry the picked model: {acts[-1:]}, {picked}")
    require(card(window.read(), title)[0] != "todo", "the sent task stopped in To Do")

    # Change projects without leaking the task across boards.
    for label, pid in (("Finances", "p_fin"), (BOARD_TITLE, "p_gimme")):
        window.click("board-picker")
        if label == "Finances":
            # The open menu over its dim scrim: its rows must read above the columns.
            window.wait(lambda f: board(f)["picker"] and visible(f, "board-project:Finances"),
                        "the project picker did not open")
            shot(window, out, "picker-open")
        window.click(f"board-project:{label}")
        frame = window.wait(lambda f: board(f)["project"] == pid and board(f)["loaded"]
                            and not board(f)["picker"], f"project picker did not switch to {label}")
        require((card(frame, title)[1] is not None) == (pid == "p_gimme"), "wrong project's task")

    # Triage: the agent starts a real chat on the next reads.
    window.click(f"board-card:{title}")
    frame = window.wait(lambda f: card(f, title)[0] == "running" and card(f, title)[1]["session"], "no chat started")
    session = card(frame, title)[1]["session"]
    original_title = title
    for title in ("Launch email plan", "Revised launch email plan"):
        log.with_name("board-session-title").write_text(
            json.dumps({"session_id": session, "title": title}), encoding="utf-8")
        frame = window.wait(lambda f: (card(f, title)[1] or {}).get("session") == session
                            and f"board-card:{title}" in f["anchors"],
                            "the card did not paint the current session name")
        require(card(frame, title)[1]["body"] == original_title, "naming rewrote the original task")
        bring_into_view(window, f"board-card:{title}")
    window.wait(lambda f: (board(f)["panel"] or {}).get("mode") == "chat" and board(f)["panel"]["session"] == session,
                "the panel did not show the card's chat")
    frame = window.wait(lambda f: f["state"]["session"] == session and any(
        role == "user" and text.startswith("Draft the launch") for role, text in f["state"]["messages"]),
        "the panel is not the real transcript")
    require(board(frame)["layoutTiles"] == baseline["tabs"], "the panel's chat joined the workspace layout")
    shot(window, out, "chat-panel")
    check_drag_reference(window, out, log)
    # The chat's unsent words stay with the chat across switching; while a To Do
    # item shows, the keys are the workspace's own chat again.
    window.click("draft")
    window.ids.type_ascii("hold this thought")
    window.state(draft="hold this thought")
    window.click("board-card:Plan the onboarding tour with screenshots")
    window.wait(lambda f: (board(f)["panel"] or {}).get("mode") == "todo"
                and f["state"]["draft"] == baseline["draft"], "the workspace's chat did not get the keys back")
    close_panel(window)
    shot(window, out, "session-named-card")
    window.click(f"board-card:{title}")
    window.state(session=session, draft="hold this thought")

    # Drag back to To Do: a real stop, the chat and its draft kept, the chat off the sidebar.
    close_panel(window)
    drag(window, f"board-card:{title}", "board-column:todo", "todo")
    title = original_title
    frame = window.wait(lambda f: card(f, title)[0] == "todo" and card(f, title)[1]["pending"] is None,
                        "the card did not stop into To Do")
    require(card(frame, title)[1]["session"] == session, "stopping lost the chat")
    card_id = card(frame, title)[1]["id"]
    flag(log, "board-run-hold", False)
    bring_into_view(window, f"board-card:{title}")
    window.click(f"board-card:{title}")
    window.wait(lambda f: (board(f)["panel"] or {}).get("mode") == "todo", "the stopped card's panel is not its text")
    require(f"stored:{session}" not in window.read()["anchors"], "a shelved chat is listed in the sidebar")
    require(board(window.read())["boardParked"] >= 1, "the chat's draft was not kept")
    require(not any(name.startswith("parked-draft-") for name in window.read()["anchors"]),
            "the board's parked draft shows in the sidebar")

    # Right-click a To Do card -> Delete: the task goes, its chat comes back to the sidebar.
    close_panel(window)
    bring_into_view(window, f"board-card:{title}")
    window.right_click(f"board-card:{title}")
    window.wait(lambda f: "board-card-delete" in f["anchors"], "right-click did not open the card menu")
    shot(window, out, "card-menu")
    window.ids.key("Escape")
    window.wait(lambda f: "board-card-delete" not in f["anchors"] and card(f, title)[1] is not None,
                "Escape did not close the card menu")
    window.right_click(f"board-card:{title}")
    window.click("board-card-delete")
    window.wait(lambda f: card(f, title)[1] is None and "board-card-delete" not in f["anchors"],
                "the deleted card is still on the board")
    require(any(c["method"] == "projects.board.delete" and c["params"] == {"project_id": "p_gimme", "id": card_id}
                for c in calls(log)), "no delete was sent")
    window.wait(lambda f: f"stored:{session}" in f["anchors"], "the deleted task's chat did not return to the sidebar")
    # Started work has no Delete.
    bring_into_view(window, "board-card:Fix the login timeout")
    window.right_click("board-card:Fix the login timeout")
    time.sleep(0.3)
    require("board-card-delete" not in window.read()["anchors"], "a started card offered Delete")

    check_mark_done(window, out, log)

    check_unread(window, out, log)
    # Opening a chat from the sidebar was the person's own navigation: from here the board must
    # leave that workspace exactly as it is.
    now = window.wait(lambda f: board(f)["panel"] is None, "the reopened board kept a panel")["state"]
    baseline = {key: now[key] for key in baseline}

    # Needs You: answer the question in the real chat; the work resumes.
    close_panel(window)
    bring_into_view(window, "board-card:Choose the icon set")
    window.click("board-card:Choose the icon set")
    window.wait(lambda f: "composer-prompt/Outline" in f["anchors"], "the question is not answerable in the panel")
    shot(window, out, "needs-you")
    window.click("composer-prompt/Outline")
    window.wait(lambda f: card(f, "Choose the icon set")[0] == "pr_open", "answering did not resume the card")
    check_session_controls(window, out, "board-icons")

    # Merge: confirm shows the exact PR; a moved head is refused, never merged early.
    close_panel(window)
    bring_into_view(window, "board-card:Add dark theme tokens")
    window.click("board-card:Add dark theme tokens")
    window.wait(lambda f: board(f)["panelProgress"] == 1 and f["state"]["session"] == "board-theme"
                and "board-action:merge" in f["anchors"], "the PR panel did not settle")
    window.click("board-action:merge")
    frame = window.wait(lambda f: board(f)["confirm"] is not None, "Merge did not ask first")
    confirm = board(frame)["confirm"]
    require((confirm["repo"], confirm["number"], confirm["base"]) == ("acme/gimme", 42, "main"),
            f"the confirmation is not the real PR: {confirm}")
    shot(window, out, "merge-confirm")
    flag(log, "board-pr-push")
    window.wait(lambda f: card(f, "Add dark theme tokens")[1]["pr"]["headSha"] != confirm["headSha"],
                "the pushed head never arrived")
    window.click("board-merge-confirm")
    frame = window.wait(lambda f: (card(f, "Add dark theme tokens")[1]["note"] or "").startswith("Not merged"),
                        "a stale merge was not refused")
    require(card(frame, "Add dark theme tokens")[0] == "pr_open", "the card merged optimistically")
    window.click("board-action:merge")
    frame = window.wait(lambda f: board(f)["confirm"] is not None, "Merge did not ask again")
    require(board(frame)["confirm"]["headSha"] == card(frame, "Add dark theme tokens")[1]["pr"]["headSha"],
            "the new confirmation is not the new head")
    window.click("board-merge-confirm")
    window.wait(lambda f: card(f, "Add dark theme tokens")[0] == "done", "the confirmed merge did not land")
    check_dates_and_dismiss(window, out, log)

    # Merged elsewhere: the board follows, the card sliding into Done.
    check_card_travel(window, out, log)

    check_board_settings(window, out)

    # Narrow: the panel takes the board; Back returns to the columns.
    close_panel(window)
    window.resize("narrow")
    bring_into_view(window, "board-card:Set up CI")
    window.click("board-card:Set up CI")
    window.wait(lambda f: (board(f)["panel"] or {}).get("card") and "board-panel-back" in f["anchors"]
                and "board-column:todo" not in f["anchors"], "the narrow panel did not take the board")
    shot(window, out, "narrow-panel")
    window.click("board-panel-back")
    window.wait(lambda f: board(f)["panel"] is None and "board-column:todo" in f["anchors"], "Back did not return")
    shot(window, out, "narrow")
    check_wheel_axes(window)
    window.resize("wide")

    # Close mid-slide, then all the way: the workspace is exactly as it was.
    hold = window.observe.with_suffix(".sidebar-animation-hold")
    hold.touch()
    try:
        window.click("board-close")
        window.wait(lambda f: not board(f)["open"] and abs(board(f)["progress"] - 0.5 ** 3) < 0.01, "the slide did not hold")
        shot(window, out, "closing")
    finally:
        hold.unlink(missing_ok=True)
    frame = window.wait(lambda f: board(f)["progress"] == 0 and "project-board" not in f["anchors"]
                        and f["state"]["tabs"] == baseline["tabs"], "the board did not slide away")
    now = frame["state"]
    require({key: now[key] for key in baseline} == baseline,
            f"closing the board did not restore the workspace: {baseline} vs {now}")

    # Unsent To Do text survives a relaunch, then reaches the gateway.
    window.click(f"projects-menu-item:{BOARD_TITLE}")
    window.wait(lambda f: board(f)["settled"] and board(f)["loaded"], "the board did not reopen")
    bring_into_view(window, "board-card:Write release notes")
    window.click("board-card:Write release notes")
    window.wait(lambda f: (board(f)["panel"] or {}).get("bodyFocused"), "draft did not receive focus")
    flag(log, "board-save-fail")
    window.ids.key("End", "Control_L")
    window.ids.type_ascii(" for beta")
    kept = "Write release notes\nCover the new board and the faster sidebar. for beta"
    window.wait(lambda f: (card(f, "Write release notes")[1] or {}).get("saveError"), "the refused save was not shown")
    shot(window, out, "not-saved")
    window.stop()
    flag(log, "board-save-fail", False)
    # Reuse the runner's capture adapter (e.g. Gamescope), not a raw X11 window.
    with type(window)(window.runner, private=window.private) as again:
        frame = again.wait(lambda f: f["state"]["boot"] == "ready", "the relaunch did not connect")
        restored = frame["state"]
        require(restored["tabs"] == baseline["tabs"] and restored["draft"] == baseline["draft"],
                "the relaunch lost the workspace")
        again.click(f"projects-menu-item:{BOARD_TITLE}")
        again.wait(lambda f: board(f)["open"] and (card(f, "Write release notes")[1] or {}).get("body") == kept
                   and not card(f, "Write release notes")[1]["saving"]
                   and any(c["method"] == "projects.board.save" and c["params"]["body"] == kept for c in calls(log)),
                   "unsent To Do text did not survive the relaunch")
        shot(again, out, "restored")
        again.ids.key("Escape")
        again.wait(lambda f: not board(f)["open"], "Escape did not close the board")
        again.png(out / "shell-quota-refreshed.png")
        again.resize("wide")
        check_navigation_with_board_tile(again)
        again.png(out / "board-empty-navigation.png")
        check_clear_done(again, out)
    print("Project board journey passed", flush=True)
