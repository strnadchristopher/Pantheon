"""Real native input journey: sidebar/Home consume only a sole empty session tab."""
import json
import time

from parity_driver import apply_rect, require


HISTORY = "navigation-history"
EMPTY = "navigation-empty"
RUNNING = "navigation-running"
LOADING = "navigation-loading"


def check_short_drafts(window, reset, open_stored, shot):
    """One stray character survives switching chats; closing its chat saves no draft of it."""
    def parked(frame):
        return {name for name in frame["anchors"] if name.startswith("parked-draft-")}

    def close_with(text):
        reset()
        before = parked(window.read())
        window.click("draft")
        window.ids.type_ascii(text)
        key = window.state(draft=text)["state"]["navigationTabs"][0]["key"]
        open_stored(HISTORY)
        window.state(tabs=2)
        window.ids.key("Left", "Control_L", "Alt_L")
        window.state(draft=text, session=None, tabs=2)
        window.ids.key("w", "Control_L")
        window.wait(lambda f: all(t["key"] != key for t in f["state"]["navigationTabs"]),
                    f"the chat holding {text!r} did not close")
        time.sleep(0.4)
        return parked(window.read()) - before

    require(not close_with("h"), "a one-character draft was listed")
    shot("short-draft-dropped")
    require(len(close_with("fix")) == 1, "a three-character draft was not kept")
    shot("draft-at-threshold")


def journey(window, out, log):
    from shell_acceptance import reset_journey_chat

    def shot(name):
        window.ids.move(0, 0)
        window.png(out / f"empty-tab-{name}.png")
        frame = window.read()
        (out / f"empty-tab-{name}.json").write_text(json.dumps(frame), encoding="utf-8")
        return frame

    def reset():
        reset_journey_chat(window)
        return window.state(tabs=1, session=None, messages=[], draft="", running=False,
                            refreshing=False, home=False)

    def open_stored(sid):
        window.click(f"stored:{sid}")
        return window.state(session=sid, refreshing=False)

    def navigate(destination, count):
        window.click("noah-home" if destination == "home" else f"stored:{HISTORY}")
        return window.wait(
            lambda f: f["state"]["tabs"] == count
            and (f["state"]["home"] if destination == "home"
                 else f["state"]["session"] == HISTORY),
            f"{destination}: expected {count} tabs after real navigation",
        )

    # Actual GPUI layout boxes, including the existing 20px eye and 16px folder.
    reset()
    check_sidebar_gaps(window, out)
    shot("gaps")
    check_search_keyboard(window)

    for destination in ("sidebar", "home"):
        # Both a brand-new local tab and a confirmed empty stored chat qualify.
        for source in ("local", "stored"):
            initial = reset()
            if source == "stored":
                initial = open_stored(EMPTY)
                require(initial["state"]["tabs"] == 1, "opening empty stored chat left the placeholder")
                require(not initial["state"]["messages"], "empty fixture unexpectedly has history")
            old = initial["state"]["navigationTabs"][0]["key"]
            frame = navigate(destination, 1)
            require(all(t["key"] != old for t in frame["state"]["navigationTabs"]),
                    "empty tab survived replacement")
            shot(f"{destination}-replace-{source}")

        for guard in ("text", "whitespace", "messages", "multiple", "attachments",
                      "running", "loading", "submission"):
            reset()
            gate = None
            try:
                # health: allow HX011 -- each guard is a distinct UI setup step in one scripted journey; a handler table would only scatter it
                if guard in ("text", "whitespace"):
                    text = "Keep this draft" if guard == "text" else "   "
                    window.click("draft")
                    window.ids.type_ascii(text)
                    window.state(draft=text)
                elif guard == "messages":
                    open_stored(HISTORY)
                    # A different sidebar row is needed when protecting HISTORY.
                elif guard == "multiple":
                    # New chat reuses a blank pane; the split shortcut always adds one.
                    window.click("draft")
                    window.ids.key("Return", "Control_L", "Alt_L")
                    window.state(tabs=2, draft="")
                elif guard == "attachments":
                    path = window.observe.parent / "navigation-notes.txt"
                    path.write_text("Keep this attachment", encoding="utf-8")
                    (window.observe.parent / "composer-files.json").write_text(json.dumps([str(path)]))
                    window.click("composer-attach")
                    window.wait(lambda f: len(f["state"]["composerAttachments"]) == 1,
                                "attachment chooser did not add the file")
                elif guard == "running":
                    open_stored(RUNNING)
                    window.state(running=True, messages=[])
                elif guard == "loading":
                    gate = log.with_name("navigation-resume.hold")
                    gate.touch()
                    window.click(f"stored:{LOADING}")
                    frame = window.state(session=LOADING, refreshing=True, tabs=1, messages=[])
                    key = frame["state"]["navigationTabs"][0]["key"]
                    frame = window.wait(lambda f: f"opening{key}" in f["anchors"]
                                        and f"openingArea{key}" in f["anchors"],
                                        "opening-chat status did not paint")
                    text = apply_rect(frame["anchors"][f"opening{key}"])
                    area = apply_rect(frame["anchors"][f"openingArea{key}"])
                    for axis in (0, 1):
                        offset = (text[axis] + text[axis + 2]) / 2 - (area[axis] + area[axis + 2]) / 2
                        require(abs(offset) <= 1, f"'Opening chat…' is {offset:.1f}px off centre on axis {axis}")
                    shot(f"{destination}-opening")
                elif guard == "submission":
                    gate = log.with_name("composer-create-hold")
                    gate.touch()
                    window.click("draft")
                    window.ids.type_ascii("Keep this pending send")
                    window.ids.key("Return")
                    window.wait(lambda f: f["state"]["refreshing"] and not f["state"]["draft"]
                                and f["state"].get("optimisticSend"), "creation gate did not hold the send")
                before = window.read()["state"]["navigationTabs"]
                if guard == "messages" and destination == "sidebar":
                    window.click(f"stored:{EMPTY}")
                    frame = window.state(session=EMPTY, tabs=2)
                else:
                    frame = navigate(destination, len(before) + 1)
                after = {tab["key"]: tab for tab in frame["state"]["navigationTabs"]}
                for tab in before:
                    require(tab["key"] in after, f"{destination}/{guard}: original tab was discarded")
                    for field in ("draft", "messages", "attachments", "outbox", "running"):
                        require(after[tab["key"]][field] == tab[field],
                                f"{destination}/{guard}: original {field} changed")
                shot(f"{destination}-preserve-{guard}")
            finally:
                if gate:
                    gate.unlink(missing_ok=True)
            window.wait(lambda f: all(not t["refreshing"] for t in f["state"]["navigationTabs"]),
                        "background request did not finish after the fixture gate released")

    check_short_drafts(window, reset, open_stored, shot)

    # New chat on a blank pane keeps that pane instead of stacking another.
    blank = reset()["state"]["navigationTabs"][0]["key"]
    window.click("new-chat")
    frame = window.state(tabs=1, draft="")
    require(frame["state"]["navigationTabs"][0]["key"] == blank, "New chat replaced the blank pane")

    # Reopening an already open destination selects it without dropping any tabs.
    reset()
    open_stored(HISTORY)
    window.click("new-chat")
    window.state(tabs=2)
    # A second New chat focuses the blank pane just made rather than adding a third.
    window.click("new-chat")
    window.state(tabs=2, draft="")
    before = window.read()["state"]["navigationTabs"]
    navigate("sidebar", 2)
    require({t["key"] for t in before} == {t["key"] for t in window.read()["state"]["navigationTabs"]},
            "selecting an open session changed the tab set")
    shot("select-existing")

    def centred(frame, anchor, area, what):
        text = apply_rect(frame["anchors"][anchor])
        box = apply_rect(frame["anchors"][area])
        for axis in (0, 1):
            offset = (text[axis] + text[axis + 2]) / 2 - (box[axis] + box[axis + 2]) / 2
            require(abs(offset) <= 1, f"{what} is {offset:.1f}px off centre on axis {axis}")

    # A blank chat says how to start, once, centred in the thread area.
    key = reset()["state"]["navigationTabs"][0]["key"]
    frame = window.wait(lambda f: f"blankHint{key}" in f["anchors"], "blank chat hint did not paint")
    centred(frame, f"blankHint{key}", f"blankHintArea{key}", "the blank chat hint")
    shot("blank-hint")
    open_stored(HISTORY)
    window.wait(lambda f: not any(name.startswith("blankHint") for name in f["anchors"])
                and len(f["state"]["messages"]) > 0, "the hint stayed on a chat with messages")

    # Eight chats fill the layout: the next one is refused out loud, and the words go once one closes.
    reset()
    for count in range(2, 9):
        window.ids.key("Return", "Control_L", "Alt_L")
        window.state(tabs=count)
    window.ids.key("Return", "Control_L", "Alt_L")
    frame = window.wait(lambda f: "layout-full-notice" in f["anchors"], "a ninth chat was refused without a notice")
    require(frame["state"]["tabs"] == 8, "a ninth chat opened")
    # Readable: inside the active tile's header, not clipped by its neighbours.
    notice = apply_rect(frame["anchors"]["layout-full-notice"])
    headers = [apply_rect(rect) for name, rect in frame["anchors"].items() if name.startswith("chat-header/")]
    require(any(h[0] <= notice[0] and notice[2] <= h[2] and h[1] <= notice[1] and notice[3] <= h[3]
                for h in headers), f"the notice {notice} is not inside a chat header")
    shot("layout-full")
    # New chat with a blank pane in the layout focuses it, so it is not refused.
    window.ids.key("n", "Control_L")
    time.sleep(0.2)
    require(window.read()["state"]["tabs"] == 8, "New chat added a ninth pane")
    window.ids.key("w", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["tabs"] == 7 and "layout-full-notice" not in f["anchors"],
                "the full-layout notice outlived the close")
    check_narrow_full_layout(window)
    reset()

    # A truly empty first launch: the welcome, then the first blank chat.
    from frame_capture import CaptureError
    from parity_driver import Window

    def first_shot(first, name):
        time.sleep(0.3)
        (out / f"empty-tab-{name}.json").write_text(json.dumps(first.read()), encoding="utf-8")
        try:
            first.png(out / f"empty-tab-{name}.png")
        except CaptureError as error:
            # Gamescope captures only the journey's own window; the observation still stands.
            print(f"empty-tab {name}: no screenshot ({error})", flush=True)

    import os
    rows = os.environ.get("PARITY_SESSION_ROWS")
    os.environ["PARITY_SESSION_ROWS"] = "0"  # no seeded history for this launch
    try:
        first = Window(window.runner, first=True)
    finally:
        if rows is None:
            os.environ.pop("PARITY_SESSION_ROWS")
        else:
            os.environ["PARITY_SESSION_ROWS"] = rows
    with first:
        frame = first.wait(lambda f: f["state"]["boot"] in ("welcome", "ready"), "first launch did not settle")
        first_shot(first, "first-launch")
        if frame["state"]["boot"] == "welcome":
            first.ids.key("Escape")
            first.ready()
        first_shot(first, "first-chat")
    print("Empty-tab sidebar/Home replacement, preservation, live gaps, blank hint and full layout passed",
          flush=True)


def check_narrow_full_layout(window):
    window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=8)
    window.runner.contract["viewports"]["layout-full-narrow"] = [400, 620]
    window.resize("layout-full-narrow")
    window.ids.key("Return", "Control_L", "Alt_L")
    frame = window.wait(lambda f: "layout-full-notice" in f["anchors"],
                        "the narrow layout did not show the full-layout notice")
    require(frame["state"]["tabs"] == 8, "a ninth chat opened in the narrow layout")
    key = frame["state"]["activeKey"]
    anchors = frame["anchors"]
    close_name = f"tile-close-{key}"
    require(close_name in anchors, f"Close did not paint in narrow pane {key}")
    close = apply_rect(anchors[close_name])
    header = apply_rect(anchors[f"chat-header/{key}"])
    require(header[0] <= close[0] < close[2] <= header[2]
            and header[1] <= close[1] < close[3] <= header[3],
            f"Close {close} is clipped by the narrow pane {header}")
    notice = apply_rect(anchors["layout-full-notice"])
    require(header[0] <= notice[0] < notice[2] <= close[0]
            and header[1] <= notice[1] < notice[3] <= header[3],
            f"the notice {notice} does not fit alongside Close {close} in {header}")
    window.click(close_name)
    window.wait(lambda f: f["state"]["tabs"] == 7 and "layout-full-notice" not in f["anchors"]
                and all(tab["key"] != key for tab in f["state"]["navigationTabs"]),
                f"clicking Close did not remove pane {key} and clear the full-layout notice")
    window.resize("wide")


def check_sidebar_gaps(window, out):
    frame = window.wait(lambda f: all(n in f["anchors"] for n in (
        "home-row-icon", "home-row-label", "projects-row-icon", "projects-row-label",
        "new-chat-icon", "new-chat-label")), "sidebar icon/label anchors did not paint")
    gaps = {}
    for name, icon, label in (
        ("Home", "home-row-icon", "home-row-label"),
        ("Projects", "projects-row-icon", "projects-row-label"),
        ("New chat", "new-chat-icon", "new-chat-label"),
    ):
        i = apply_rect(frame["anchors"][icon])
        text = apply_rect(frame["anchors"][label])
        gaps[name] = text[0] - i[2]
        require(abs(gaps[name] - 10) <= 1 / 64, f"{name}: rendered gap is {gaps[name]}, expected 10px")
    require(abs(gaps["Home"] - gaps["Projects"]) <= 1 / 64, "Home/Projects gaps differ")
    check_search_above_home(window, frame, gaps)
    (out / "empty-tab-gap-measurements.json").write_text(json.dumps(gaps), encoding="utf-8")


def check_search_above_home(window, frame, gaps):
    """Search sits directly above Home: same 12px column rhythm, and Tab order follows it."""
    anchors = frame["anchors"]
    order = ("new-chat", "sidebar-search", "noah-home", "projects-menu")
    require(all(name in anchors for name in order), "sidebar head anchors did not paint")
    boxes = [apply_rect(anchors[name]) for name in order]
    for (above, upper), (below, lower) in zip(zip(order, boxes), zip(order[1:], boxes[1:])):
        gap = lower[1] - upper[3]
        gaps[f"{above}->{below}"] = gap
        require(gap > 0, f"{below} {lower} is not below {above} {upper}")
        # The column's 12px rhythm around the moved field (Home -> Projects is unchanged from beta).
        if below in ("sidebar-search", "noah-home"):
            require(abs(gap - 12) <= 1, f"{above} -> {below}: vertical gap {gap}, expected 12px")
    search, home = boxes[1], boxes[2]
    require(abs(search[0] - home[0]) <= 1 and abs(search[2] - home[2]) <= 1,
            f"search {search} and Home {home} are not the same width")
    gaps["searchToHome"] = home[1] - search[3]


def check_search_keyboard(window):
    """Tab order follows the sidebar: New chat, search, Home; Ctrl+Shift+K still focuses search."""
    def focus_search():
        window.click("sidebar-search")
        window.wait(lambda f: f["state"]["sidebarSearch"].get("focused"), "clicking search did not focus it")

    focus_search()
    window.ids.key("Tab")
    window.wait(lambda f: not f["state"]["sidebarSearch"].get("focused"), "Tab did not leave search")
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["home"], "Tab from search then Enter did not open Home")
    focus_search()
    window.ids.key("Tab", "Shift_L")
    window.wait(lambda f: not f["state"]["sidebarSearch"].get("focused"), "Shift+Tab did not leave search")
    window.ids.key("Return")
    window.wait(lambda f: not f["state"]["home"], "Shift+Tab from search then Enter did not activate New chat")
    window.ids.key("k", "Control_L", "Shift_L")
    window.wait(lambda f: f["state"]["sidebarSearch"].get("focused"), "Ctrl+Shift+K did not focus search")
    # Hand focus back to a chat draft so the next lane's tile shortcuts reach the workspace.
    window.click("new-chat")
    window.wait(lambda f: not f["state"]["home"] and f["state"]["draftFocused"],
                "New chat did not take focus back from search")
