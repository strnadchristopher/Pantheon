"""Project Manager journey (`PARITY_PROJECT_MANAGER_ONLY=1`), synthetic only.

Real XTest pointer and keys against the synthetic `project-manager-v1` fixture: opening a
project shows its Project Manager conversation on the left and the board in a pane on the
right; In Progress cards show their latest step and Needs You cards what is needed; a thread
note carries its question; a card and a note open their thread in the pane and Back (or
Escape) returns to the board; a threads_changed update re-reads the board at once; the pane
hides to a dot while a thread needs the person; the divider resizes and resets; a thanks is
answered with a reaction alone; and the narrow window slides the board over the conversation.
"""
import json
import time

from parity_driver import apply_rect, require

PROJECT = "Gimme"
SESSION = "pm-p_gimme"
HINT = "Tell the Project Manager what needs doing"
LANES = ["needs_you", "running", "pr_open", "todo", "triage", "done"]
QUESTION = "blocked/board-icons"


def board(frame):
    return frame["state"]["board"]


def manager(frame):
    return board(frame)["manager"]


def lane(frame, status):
    return next(item for item in manager(frame)["lanes"] if item["status"] == status)


def card(frame, title):
    for status, column in board(frame)["columns"].items():
        for item in column:
            if item["title"] == title:
                return status, item
    return None, None


def line(frame, title):
    for item in manager(frame)["lanes"]:
        for entry in item["lines"]:
            if entry["title"] == title:
                return entry
    return None


def rect(frame, name):
    return apply_rect(frame["anchors"][name])


def rest_pointer(window):
    """Park the pointer on the conversation's empty margin, so no tooltip or hover is in the shot."""
    frame = window.read()
    left, top, _, _ = apply_rect(frame["anchors"]["project-board"])
    window.ids.move_in_client(window.window, round(left + 8), round(top + 70))


def shot(window, out, name, settle=0.35):
    rest_pointer(window)
    time.sleep(settle)
    window.png(out / f"{name}.png")
    (out / f"{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


def thread_open(frame, title):
    _, item = card(frame, title)
    return (item is not None and (board(frame)["panel"] or {}).get("card") == item["id"]
            and board(frame)["panelProgress"] == 1 and "pm-thread" in frame["anchors"])


def board_back(frame):
    return board(frame)["panel"] is None and board(frame)["panelProgress"] == 0 \
        and "pm-thread" not in frame["anchors"]


def reveal_note(window, name):
    from shared_home_acceptance import reveal_in_transcript
    reveal_in_transcript(window, name)


def open_project(window, out):
    window.resize("wide")
    before = window.read()["state"]
    baseline = {key: before[key] for key in ("tabs", "activeTile", "layout", "session", "draft")}
    window.click("projects-menu")
    window.wait(lambda f: f"projects-menu-item:{PROJECT}" in f["anchors"], "the Projects menu did not expand")
    window.click(f"projects-menu-item:{PROJECT}")
    frame = window.wait(lambda f: board(f)["open"] and board(f)["settled"] and board(f)["loaded"]
                        and manager(f)["view"] and manager(f)["session"] == SESSION and manager(f)["active"]
                        and manager(f)["paneProgress"] == 1 and "pm-stage" in f["anchors"]
                        and "pm-pane" in f["anchors"] and f["state"]["session"] == SESSION,
                        "the project did not open as its Project Manager beside the board")
    state = manager(frame)
    require(state["placeholder"] == HINT, f"the composer does not invite work: {state['placeholder']}")
    require(state["beside"] and state["paneOpen"], "the board pane is not open beside the conversation")
    stage, pane = rect(frame, "pm-stage"), rect(frame, "pm-pane")
    require(stage[2] <= pane[0] + 1, f"the conversation is not left of the board: {stage} {pane}")
    require(abs((pane[2] - pane[0]) - state["paneWidth"]) <= 2, "the pane is not the width the split gives it")
    require(board(frame)["layoutTiles"] == baseline["tabs"], "the project view changed the workspace's tiles")
    # The Project Manager is opened from its project, never listed as a chat.
    require(f"stored:{SESSION}" not in frame["anchors"], "the Project Manager is listed as an ordinary chat")
    # Lanes put what needs the person first; an empty lane folds to a rail.
    require([item["status"] for item in state["lanes"]] == LANES, f"lane order: {state['lanes']}")
    require(lane(frame, "triage")["collapsed"] and "pane-rail:triage" in frame["anchors"],
            "the empty Triage lane did not fold to a rail")
    require(not lane(frame, "needs_you")["collapsed"] and "pane-lane:needs_you" in frame["anchors"],
            "Needs You is not open")
    # One supporting line per card: the live step, and what is needed.
    login = line(frame, "Fix the login timeout")
    require(login and login["line"] == "terminal · cargo test -p auth" and login["tone"] == "Working",
            f"In Progress does not show its latest step: {login}")
    icons = line(frame, "Choose the icon set")
    require(icons and icons["line"] == "Which icon set should ship?" and icons["tone"] == "Attention",
            f"Needs You does not say what is needed: {icons}")
    require(f"board-card-line:{icons['id']}" in frame["anchors"], "the Needs You line is not painted")
    require(line(frame, "Add dark theme tokens")["tone"] == "Pr", "PR Open does not show its PR state")
    shot(window, out, "pm-default")
    return baseline


def check_note(window, out):
    reveal_note(window, f"pm-note-question/{QUESTION}")
    frame = window.read()
    for name in (f"pm-note/{QUESTION}", f"pm-note-hint/{QUESTION}", f"task-notice-open/{QUESTION}"):
        require(name in frame["anchors"], f"{name} did not paint on the thread note")
    shot(window, out, "pm-question-note")
    # A note opens its thread in the pane, beside the conversation.
    window.click(f"pm-note/{QUESTION}", from_edge=(24, 14))
    window.wait(lambda f: thread_open(f, "Choose the icon set") and f["state"]["session"] == "board-icons",
                "the thread note did not open its thread in the pane")
    require(manager(window.read())["session"] == SESSION, "opening the note replaced the conversation")
    window.ids.key("Escape")
    window.wait(lambda f: board_back(f) and board(f)["open"], "Escape did not return to the board")


def check_thread(window, out, log):
    frame = window.read()
    before = rect(frame, "pane-lane:needs_you")
    window.click("board-card:Fix the login timeout")
    frame = window.wait(lambda f: thread_open(f, "Fix the login timeout") and f["state"]["session"] == "board-login"
                        and (board(f)["panel"] or {}).get("mode") == "chat",
                        "the card did not open its thread in the pane")
    for name in ("pm-thread-back", "pm-thread-title", "pm-thread-status", "board-action:stop"):
        require(name in frame["anchors"], f"the thread header has no {name}")
    thread, stage = rect(frame, "pm-thread"), rect(frame, "pm-stage")
    require(thread[0] >= stage[2] - 1, "the thread did not open in the pane")
    require(manager(frame)["session"] == SESSION and "pm-stage" in frame["anchors"],
            "the conversation left the stage")
    shot(window, out, "pm-thread-open")
    window.click("pm-thread-back")
    frame = window.wait(board_back, "Back did not return to the board")
    require(rect(frame, "pane-lane:needs_you") == before, "the board did not come back where it was")
    require(frame["state"]["session"] == SESSION, "the keys did not go back to the Project Manager")

    # A board change announced on the Project Manager is read at once.
    seen = manager(frame)["threadsChanged"]
    log.with_name("pm-board-change").touch()
    window.wait(lambda f: manager(f)["threadsChanged"] > seen
                and (line(f, "Tune the cache") or {}).get("line") == "edit file · src/cache/policy.rs",
                "threads_changed did not re-read the board")

    # Opening a finished thread reads it.
    log.with_name("board-finish").write_text(json.dumps(["Tune the cache"]), encoding="utf-8")
    window.wait(lambda f: card(f, "Tune the cache")[0] == "needs_you" and card(f, "Tune the cache")[1]["unread"],
                "the finished thread was not unread")
    window.click("board-card:Tune the cache")
    window.wait(lambda f: thread_open(f, "Tune the cache") and not card(f, "Tune the cache")[1]["unread"],
                "opening the thread did not read it")
    window.click("pm-thread-back")
    window.wait(board_back, "Back did not return to the board")


def check_pane(window, out):
    window.click("pm-pane-toggle")
    frame = window.wait(lambda f: not manager(f)["paneOpen"] and manager(f)["paneProgress"] == 0
                        and "pm-pane" not in f["anchors"] and "pm-pane-dot" in f["anchors"],
                        "hiding the board did not leave a dot for the thread that needs you")
    require(manager(frame)["dot"], "the probe reports no dot")
    require(abs(rect(frame, "pm-stage")[2] - rect(frame, "project-board")[2]) <= 2,
            "the conversation did not take the whole view")
    shot(window, out, "pm-pane-hidden-dot")
    window.click("pm-pane-toggle")
    frame = window.wait(lambda f: manager(f)["paneOpen"] and manager(f)["paneProgress"] == 1
                        and "pm-pane" in f["anchors"] and "pm-pane-dot" not in f["anchors"],
                        "the board pane did not come back")
    # With a thread open in the pane, the divider still drags toward the pane (O1: the thread's
    # layer took the pointer, so the conversation could only be made narrower).
    window.click("board-card:Fix the login timeout")
    window.wait(lambda f: thread_open(f, "Fix the login timeout"), "the card did not open its thread in the pane")
    frame = window.read()
    width = manager(frame)["paneWidth"]
    drag_divider(window, "pm-divider", 160)
    frame = window.wait(lambda f: manager(f)["paneWidth"] <= width - 100 and not manager(f).get("divider"),
                        f"the divider did not follow the pointer over the open thread: {manager(window.read())}")
    shot(window, out, "pm-divider-over-thread")
    narrowed = manager(frame)["paneWidth"]
    drag_divider(window, "pm-divider", -160)
    window.wait(lambda f: abs(manager(f)["paneWidth"] - min(narrowed + 160, f_max(f))) <= 2
                and not manager(f).get("divider"),
                f"the divider did not come back over the conversation: {manager(window.read())}")
    reset_divider(window, "pm-divider", manager, width)
    window.click("pm-thread-back")
    window.wait(board_back, "Back did not return to the board")

    # The divider resizes the split both ways; a double-click puts it back.
    check_divider(window, "pm-divider", "pm-stage", "pm-pane", manager, log=out / "pm-divider.json")


def f_max(frame):
    """The widest the project view's pane may be: the view less the conversation's minimum."""
    return manager(frame)["width"] - manager(frame)["stageMin"]


def drag_divider(window, name, dx, steps=10):
    """Hold the divider and carry it `dx` pixels in `steps` real pointer moves."""
    left, top, right, bottom = rect(window.read(), name)
    x, y = round((left + right) / 2), round((top + bottom) / 2)
    ids = window.ids
    ids.move_in_client(window.window, x, y)
    ids.button(True)
    try:
        for step in range(1, steps + 1):
            ids.move_in_client(window.window, x + round(dx * step / steps), y)
            time.sleep(0.02)
    finally:
        ids.button(False)


def reset_divider(window, name, split, width):
    left, top, right, bottom = rect(window.read(), name)
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(2):
        window.ids.button(True)
        window.ids.button(False)
    window.wait(lambda f: split(f)["permille"] is None and abs(split(f)["paneWidth"] - width) <= 1,
                "double-clicking the divider did not reset the split")


def check_divider(window, name, stage, pane, split, log=None):
    """The divider drags the pane wider and narrower, stops at each side's minimum, and a
    double-click puts the default back (O1: the conversation could only be made narrower)."""
    frame = window.read()
    width, total = split(frame)["paneWidth"], split(frame)["width"]
    trail = []
    # Toward the conversation: the pane widens.
    drag_divider(window, name, -120)
    frame = window.wait(lambda f: split(f)["permille"] is not None and split(f)["paneWidth"] >= width + 100,
                        "dragging the divider left did not widen the pane")
    trail.append(split(frame)["paneWidth"])
    # Back past where it began, toward the pane: the conversation widens.
    drag_divider(window, name, 240)
    frame = window.wait(lambda f: split(f)["paneWidth"] <= width - 100,
                        f"dragging the divider right did not widen the conversation: {split(window.read())}")
    trail.append(split(frame)["paneWidth"])
    conversation = rect(frame, stage)
    require(conversation[2] - conversation[0] >= total - width + 90,
            f"the conversation did not take the room the pane gave up: {conversation}")
    # As far as it goes (the pointer stays in the window): the pane keeps its minimum, the
    # conversation its own.
    bounds, grip = (rect(frame, stage)[0], rect(frame, pane)[2]), rect(frame, name)
    drag_divider(window, name, round(bounds[1] - 6 - (grip[0] + grip[2]) / 2), steps=20)
    narrow = window.wait(lambda f: split(f)["divider"] is False, "the divider stayed held")
    trail.append(split(narrow)["paneWidth"])
    require(split(narrow)["paneWidth"] >= split(narrow)["paneMin"] - 1,
            f"the pane went under its minimum: {split(narrow)}")
    grip = rect(narrow, name)
    drag_divider(window, name, round(bounds[0] + 6 - (grip[0] + grip[2]) / 2), steps=20)
    wide = window.wait(lambda f: split(f)["divider"] is False, "the divider stayed held")
    trail.append(split(wide)["paneWidth"])
    room = rect(wide, stage)
    require(room[2] - room[0] >= split(wide)["stageMin"] - 2,
            f"the conversation went under its minimum: {room} {split(wide)}")
    if log is not None:
        log.write_text(json.dumps({"start": width, "total": total, "trail": trail}), encoding="utf-8")
    reset_divider(window, name, split, width)


def inside(frame, name, area):
    if name not in frame["anchors"]:
        return False
    left, _, right, _ = rect(frame, name)
    a_left, _, a_right, _ = rect(frame, area)
    return left >= a_left - 1 and right <= a_right + 1


def check_drag(window, log):
    """The pane is still the board: a folded rail opens on a click and under a held card, and a
    To Do card dragged onto it starts."""
    from project_board_acceptance import drag, wheel
    title = "Write release notes"
    for _ in range(12):
        frame = window.read()
        if inside(frame, "pane-rail:triage", "pm-pane") and inside(frame, f"board-card:{title}", "pm-pane"):
            break
        left, top, right, _ = rect(frame, "pm-pane")
        wheel(window, (left + right) / 2, top + 60, 3, shift=True)
    else:
        raise RuntimeError("Shift+wheel never brought To Do and the Triage rail into the pane")
    window.click("pane-rail:triage")
    window.wait(lambda f: not lane(f, "triage")["collapsed"] and inside(f, "pane-lane:triage", "pm-pane")
                and inside(f, "pm-lane-fold:triage", "pm-pane"),
                "a click did not open the folded lane whole in the pane")
    window.click("pm-lane-fold:triage")
    window.wait(lambda f: lane(f, "triage")["collapsed"] and "pane-rail:triage" in f["anchors"],
                "the opened lane did not fold back")
    log.with_name("board-run-hold").touch()
    try:
        drag(window, f"board-card:{title}", "pane-rail:triage", "triage")
        window.wait(lambda f: card(f, title)[0] in ("triage", "running"), "dropping on the rail did not start the task")
        calls = [json.loads(row) for row in log.with_name("project-board-calls.jsonl")
                 .read_text(encoding="utf-8").splitlines()]
        require(any(c["method"] == "projects.board.act" and c["params"]["action"] == "triage" for c in calls),
                "the drop sent no triage")
    finally:
        log.with_name("board-run-hold").unlink(missing_ok=True)


def check_reaction(window, out, log):
    window.click("draft")
    text = "Thanks, that is all for now"
    window.ids.type_ascii(text)
    window.state(draft=text)
    window.ids.key("Return")
    frame = window.wait(lambda f: any(name.startswith("message-reaction/") and name.endswith("/\U0001F44D")
                                      for name in f["anchors"]), "the reaction did not appear on the message")
    shot(window, out, "pm-reaction", settle=0.3)
    calls = [json.loads(row) for row in log.with_name("composer-calls.jsonl").read_text(encoding="utf-8-sig").splitlines()]
    submit = [c for c in calls if c.get("method") == "prompt.submit"]
    require(submit and submit[-1].get("session_id") == SESSION, "the message did not go to the Project Manager")
    # The turn ends with the reaction alone: no empty reply, no error; the stored reaction stays.
    frame = window.wait(lambda f: not f["state"]["running"] and any(
        name.startswith("message-reaction/") and not name.startswith("message-reaction/live")
        for name in f["anchors"]), "the stored reaction did not survive the turn's end")
    messages = frame["state"]["messages"]
    require(messages and messages[-1][0] == "user" and messages[-1][1] == text,
            f"a reaction-only turn left a reply bubble: {messages[-3:]}")
    time.sleep(0.6)
    frame = window.read()
    require("composer-send-failed" not in frame["anchors"], "the reaction-only turn showed an error")
    require("checkpoint" not in frame["anchors"], "a reaction-only turn was offered as unanswered")


def switch_project(window, name):
    window.click("board-picker")
    window.wait(lambda f: board(f)["picker"] and f"board-project:{name}" in f["anchors"],
                "the project picker did not open")
    window.click(f"board-project:{name}")


def check_states(window, out, log):
    """A refused resolve says why and offers Try again; a new project's Project Manager and
    board are empty and say what comes next."""
    log.with_name("pm-resolve-fail").touch()
    switch_project(window, "Finances")
    window.wait(lambda f: board(f)["project"] == "p_fin" and "pm-error" in f["anchors"]
                and "pm-retry" in f["anchors"] and manager(f)["error"], "a refused resolve did not say so")
    shot(window, out, "pm-error")
    window.click("pm-retry")
    window.wait(lambda f: manager(f)["session"] == "pm-p_fin" and "pm-intro" in f["anchors"]
                and "pm-board-empty" in f["anchors"] and f["state"]["session"] == "pm-p_fin",
                "the new project's Project Manager did not open empty")
    shot(window, out, "pm-empty")
    switch_project(window, PROJECT)
    window.wait(lambda f: manager(f)["session"] == SESSION and f["state"]["session"] == SESSION
                and "pm-intro" not in f["anchors"] and board(f)["loaded"],
                "switching back did not bring the project's own Project Manager")


def check_narrow(window, out):
    window.resize("narrow")
    frame = window.wait(lambda f: manager(f)["view"] and not manager(f)["beside"]
                        and manager(f)["paneProgress"] == 0 and "pm-stage" in f["anchors"]
                        and "pm-pane-dot" in f["anchors"], "the narrow view did not keep the conversation")
    shot(window, out, "pm-narrow")
    window.click("pm-pane-toggle")
    frame = window.wait(lambda f: manager(f)["paneProgress"] == 1 and "pm-pane" in f["anchors"],
                        "the board did not slide over the narrow conversation")
    pane, view = rect(frame, "pm-pane"), rect(frame, "project-board")
    require(abs(pane[0] - view[0]) <= 2 and abs(pane[2] - view[2]) <= 2, "the narrow board does not cover the view")
    shot(window, out, "pm-narrow-board")
    window.click("board-card:Choose the icon set")
    window.wait(lambda f: thread_open(f, "Choose the icon set"), "a card did not open in the narrow pane")
    window.click("pm-thread-back")
    window.wait(board_back, "Back did not return to the narrow board")
    window.click("pm-pane-toggle")
    window.wait(lambda f: manager(f)["paneProgress"] == 0, "the narrow board did not slide away")
    window.resize("wide")
    window.wait(lambda f: manager(f)["beside"] and manager(f)["paneProgress"] == 1, "the wide split did not return")


def check_right_sidebar(window, out):
    """The right sidebar opened over the project view sits beside it and nothing reads through it (D3).

    The board's surface is clear in a glass theme, so a board layered over the sidebar let the
    sidebar's rows show through the project view. Walglass is the look where that showed."""
    from shell_acceptance import rightbar_theme, set_appearance
    rightbar_theme(window, out, True)
    window.ids.key("d", "Control_L", "Shift_L")
    # The sash is drawn once the sidebar has finished sliding open.
    frame = window.wait(lambda f: "rightbar-sash" in f["anchors"] and board(f)["open"],
                        "Ctrl+Shift+D did not open the right sidebar over the project view")
    view, side = rect(frame, "project-board"), rect(frame, "rightbar-panel")
    require(view[2] <= side[0] + 1, f"the project view runs under the right sidebar: {view} {side}")
    require(side[2] - side[0] >= 270, f"the right sidebar is squeezed: {side}")
    shot(window, out, "pm-right-sidebar-glass")
    from PIL import Image
    with Image.open(out / "pm-right-sidebar-glass.png") as rendered:
        x = round(side[2] - 20)
        pixels = [rendered.getpixel((x, round(side[1] + fraction * (side[3] - side[1]))))
                  for fraction in (0.5, 0.7, 0.9)]
        require(pixels.count(pixels[0]) == len(pixels), f"Wallpaper reads through the sidebar: {pixels}")
    window.ids.key("d", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-panel" not in f["anchors"]
                and abs(rect(f, "project-board")[2] - side[2]) <= 2,
                "closing the right sidebar did not give the project view its width back")
    set_appearance(window)


def journey(window, out, log):
    baseline = open_project(window, out)
    # This fixture omits the stored-row marker to emulate a gateway predating the fix.
    window.click("sidebar-search")
    window.ids.type_ascii("Project Manager")
    found = window.wait(lambda f: f["state"]["sidebarSearch"]["query"] == "Project Manager"
                        and f["state"]["sidebarSearch"]["current"]
                        and not f["state"]["sidebarSearch"]["loading"],
                        "the legacy manager lookup did not return")
    require(found["state"]["sidebarSearch"]["results"] == 0, "a resolved manager leaked into chat search")
    window.ids.key("Escape")
    check_note(window, out)
    check_thread(window, out, log)
    check_pane(window, out)
    check_drag(window, log)
    check_reaction(window, out, log)
    check_states(window, out, log)
    check_narrow(window, out)
    check_right_sidebar(window, out)
    # Escape leaves the project view; the workspace is as it was.
    window.ids.key("Escape")
    frame = window.wait(lambda f: not board(f)["open"] and board(f)["progress"] == 0
                        and "project-board" not in f["anchors"], "Escape did not close the project view")
    now = frame["state"]
    require({key: now[key] for key in baseline} == baseline,
            f"closing the project view did not restore the workspace: {baseline} vs {now}")
    window.png(out / "shell-quota-refreshed.png")
    print("Project Manager journey passed", flush=True)
