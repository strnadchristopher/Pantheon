"""PARITY_REVIVE_ONLY=1: the revive-ui features against the synthetic `revive_fixture.py` lane.

Real controls through XTest, probe state checked after each step, `revive-*.png` paired with
`revive-*.json`. Adversarial steps run beside the happy path: a typed draft outranks a suggestion,
opting out stops the helper calls, an owner without the method is asked once, a refusing command
keeps the typed text, the screen keeps streaming through takeover and reconnect.
"""
import json
import time

from pane_paste_acceptance import pixel
from parity_driver import apply_rect, require
from revive_screen_fixture import SCREEN_COLORS, SCREEN_HEIGHT, SCREEN_WIDTH

CHAT = "synthetic-096"
GUESS = "Ship the synthetic notes"


def calls(log, method=None):
    path = log.with_name("revive-calls.jsonl")
    if not path.exists():
        return []
    rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
    return [row for row in rows if method is None or row["method"] == method]


def flag(log, name, on=True):
    path = log.with_name(name)
    if on:
        path.touch()
    else:
        path.unlink(missing_ok=True)


def check_new_starts_over_in_place(window, need, require, draft, send, shot):
    """`/new` is the CLI's: the same tile starts over with no history, never a new tile."""
    frame = window.read()
    sid, tabs = frame["state"].get("session"), frame["state"]["tabs"]
    require(sid == CHAT and frame["state"]["messages"], f"/new needs a chat with history first: {sid}")
    window.click("draft")
    window.ids.type_ascii("/new")
    # As `command()`: Enter before the lookup settles is queued for the completion, not run.
    need(lambda f: draft(f) == "/new" and f["state"]["slash"]["answered"] == "/new",
         "the /new lookup did not settle")
    window.ids.key("Return")
    frame = need(lambda f: not f["state"]["messages"] and draft(f) == ""
                 and not f["state"].get("refreshing"),
                 "/new did not empty this chat in place")
    require(frame["state"]["tabs"] == tabs, f"/new opened a tile: {tabs} -> {frame['state']['tabs']}")
    require(frame["state"].get("session") == sid, f"/new left the chat: {frame['state'].get('session')}")
    require("composer-notice" not in frame["anchors"], "/new reported a failure")
    shot("slash-new")
    # The tile keeps working: the next prompt is the first message of the fresh conversation.
    send("First prompt after a fresh start")
    frame = need(lambda f: not f["state"]["running"], "the turn after /new did not settle")
    users = [text for role, text in frame["state"]["messages"] if role == "user"]
    require(users == ["First prompt after a fresh start"], f"old history came back after /new: {users}")


def check_slash_like_electron(window, need, require, draft, shot):
    """Electron's `/` rules: gated commands, arrow picks, inline skill-only refs, Space takes."""
    def names(frame):
        return frame["state"].get("slashSkills") or []

    def clear():
        window.ids.key("a", "Control_L")
        window.ids.key("BackSpace")
        need(lambda f: draft(f) == "" and not names(f), "the draft did not clear")

    window.click("draft")
    window.ids.type_ascii("/")
    frame = need(lambda f: "release-notes" in names(f), "a bare / listed no skills")
    require(names(frame) == ["status", "explain", "broken", "release-notes"],
            f"commands then skills, without the terminal-only one: {names(frame)}")
    # Nothing typed after the slash: Enter is not a pick.
    window.ids.key("Down")
    window.ids.key("Down")
    window.ids.key("Up")
    window.ids.key("Return")
    need(lambda f: draft(f) == "/explain ", "Enter did not take the arrowed-to row")
    clear()

    window.ids.type_ascii("ship it /")
    frame = need(lambda f: names(f) == ["release-notes"], "an inline / must offer skills only")
    shot("slash-inline")
    window.ids.type_ascii("rel ")
    frame = need(lambda f: draft(f) == "ship it /release-notes " and not names(f),
                 "Space did not complete the inline skill")
    window.ids.type_ascii("now")
    need(lambda f: draft(f) == "ship it /release-notes now" and not names(f), "the list reopened on the argument")
    clear()

    window.ids.type_ascii("ship it /release-notes")
    frame = need(lambda f: f["state"]["slash"]["answered"] == "/release-notes", "the skill lookup did not settle")
    require(names(frame)[:1] == ["release-notes"] and "composer-slash-popover" in frame["anchors"],
            "the fully typed inline skill must stay in the list, first")
    clear()

    window.ids.type_ascii("/st")
    need(lambda f: names(f)[:1] == ["status"], "the command list did not open")
    window.ids.key("Escape")
    need(lambda f: not names(f) and draft(f) == "/st", "Escape must close the list and keep the draft")
    window.ids.type_ascii("a")
    need(lambda f: names(f)[:1] == ["status"], "typing after Escape must reopen the list")
    clear()


def screen_journey(window, out, log, need, shot, inside):
    def screen(frame):
        return frame["state"]["screen"]

    def ready(frame):
        return screen(frame)["frame"] and "screen-image" in frame["anchors"]

    def input_rows():
        return [row["params"] for row in calls(log, "fixture.screen.input")]

    def sample(name, revision):
        frame = shot(name, settle=0, park=False)
        inside(frame, "screen-image", "screen-frame")
        left, top, right, bottom = apply_rect(frame["anchors"]["screen-image"])
        w, h = right - left, bottom - top
        require(abs(w - h * SCREEN_WIDTH / SCREEN_HEIGHT) < 2, "screen aspect ratio changed")
        for quadrant, (x, y) in enumerate(((.25, .25), (.75, .25), (.25, .75), (.75, .75))):
            actual = pixel(out / f"revive-{name}.png", left + x * w, top + y * h)
            expected = SCREEN_COLORS[(quadrant + revision) % 4][::-1]  # RFB sends BGR.
            require(len(actual) == 3 and max(abs(a - b) for a, b in zip(actual, expected)) < 16,
                    f"screen revision {revision}, quadrant {quadrant}: {actual} != {expected}")

    def change_frame(revision):
        current = need(ready, "screen did not paint")
        path = log.with_name("screen-revision")
        temp = path.with_suffix(".next")
        temp.write_text(str(revision), encoding="ascii")
        temp.replace(path)
        need(lambda f: ready(f) and screen(f)["view"] == screen(current)["view"]
             and screen(f)["frames"] > screen(current)["frames"],
             "an incremental RFB update did not paint")

    def take_over(control="screen-take-over"):
        window.click(control)
        return need(lambda f: ready(f) and screen(f)["driving"], "Take over did not enable RFB input")

    def hand_back():
        window.click("screen-hand-back")
        need(lambda f: ready(f) and screen(f)["holder"] == "agent" and "screen-take-over" in f["anchors"],
             "Hand back did not return control and restore watch")

    need(lambda f: "screen-toggle" in f["anchors"], "no screen button in the header")
    window.click("screen-toggle")
    need(lambda f: "screen-layer" in f["anchors"] and "screen-chat" in f["anchors"],
         "the screen view did not open beside the chat")
    frame = need(ready, "the started screen showed no frame")
    require(screen(frame)["size"] == [SCREEN_WIDTH, SCREEN_HEIGHT], "native framebuffer lost source pixels")
    sample("screen-agent", 0)

    # Watching sends neither buttons nor keys. The next painted update fences
    # the check without an arbitrary delay.
    window.click("draft")
    window.ids.key("a")
    change_frame(1)
    require(not input_rows(), "watching sent input")
    window.ids.key("BackSpace")
    need(lambda f: not f["state"].get("draft"), "the draft did not clear before taking control")

    # Clicking the picture asks for control; that click itself never reaches the screen.
    frame = take_over("screen-image")
    require(not any(row.get("buttons") for row in input_rows()), "the click that took control was sent on")
    change_frame(2)
    sample("screen-human", 2)
    acquire = calls(log, "display.lease.acquire")[-1]["params"]
    require(acquire.get("viewer_id", "").startswith("viewer-"), "take over used no minted viewer")
    left, top, right, bottom = apply_rect(frame["anchors"]["screen-image"])
    window.ids.move_in_client(window.window, round(left + (right - left) * .25),
                              round(top + (bottom - top) * .75))
    window.ids.button(True)
    window.ids.button(False)
    # GPUI 0.2.2's X11 event coalescer drops all but the last consecutive
    # KeyRelease in one batch. Observe A's release *while Control is held*.
    def key_events():
        return [(row["key"], row["down"]) for row in input_rows() if "key" in row]

    window.ids.key_edge("Control_L", True)
    try:
        window.ids.key_edge("a", True)
        need(lambda _: (97, True) in key_events(), "the focused viewer did not forward Ctrl+A")
        window.ids.key_edge("a", False)
        need(lambda _: (97, False) in key_events(),
             "the focused viewer did not forward A's release while Control was held")
        require(key_events() == [(0xffe3, True), (97, True), (97, False)],
                f"the viewer changed the Ctrl+A chord or released Control early: {key_events()}")
    finally:
        window.ids.key_edge("Control_L", False)
    rows = input_rows()
    presses = [row for row in rows if row.get("buttons") == 1]
    require(len(presses) == 1 and abs(presses[0]["x"] - 480) < 12 and abs(presses[0]["y"] - 810) < 12,
            f"the contained image mapped to the wrong source coordinates: {presses}")
    require(any(row.get("buttons") == 0 for row in rows[rows.index(presses[0]) + 1:]),
            "pointer button-up was not forwarded")
    need(lambda _: any(row.get("key") == 0xffe3 and not row["down"] for row in input_rows()),
         "Control was left pressed")
    require(any(row.get("key") == 0xffe3 and row["down"] for row in input_rows()),
            "Control down was not forwarded")

    # A key pressed in the draft and let go in the viewer is not the screen's to release.
    window.click("draft")
    window.ids.key_edge("F8", True)
    window.click("screen-image")
    window.ids.key_edge("F8", False)
    window.ids.key("b")
    need(lambda _: (98, False) in key_events(), "the refocused viewer did not take keys")
    require((0xffc5, False) not in key_events(), "a key the viewer never saw pressed was released")

    # Escape from the focused screen releases pressed inputs but keeps the lease.
    window.ids.button(True)
    need(lambda _: sum(row.get("buttons") == 1 for row in input_rows()) == 3, "second pointer down missing")
    window.ids.key("Escape")
    need(lambda f: not screen(f)["open"] and f["state"]["draftFocused"], "Escape did not restore chat focus")
    window.ids.button(False)
    need(lambda _: input_rows()[-1].get("buttons") == 0, "closing the focused pane left a button pressed")
    require(not calls(log, "display.lease.release"), "closing the pane released the lease")
    window.click("screen-toggle")
    frame = need(lambda f: ready(f) and screen(f)["driving"], "reopening did not keep the lease")

    flag(log, "screen-drop")
    need(lambda f: ready(f) and screen(f)["driving"] and screen(f)["view"] > screen(frame)["view"],
         "a dropped RFB socket did not reconnect to the same lease")
    require(len(calls(log, "display.lease.acquire")) == 1, "display reconnect acquired a new lease")
    change_frame(3)
    sample("screen-reconnected", 3)
    hand_back()

    # The dock's other screen is a new stream of that screen, and the choice sticks.
    window.click("screen-choice-desktop")
    need(lambda f: ready(f) and screen(f)["current"] == "desktop", "the dock did not switch screens")
    observes = [row["params"] for row in calls(log, "display.observe")]
    require(observes[0].get("screen") == "browser" and observes[0].get("session_id"),
            f"opening did not ask for the agent's browser and this chat's tab: {observes[0]}")
    # Opened twice so far (Escape closed it once): only an open brings the chat's tab forward.
    require(sum("session_id" in row for row in observes) == 2 < len(observes),
            f"something other than opening the pane switched browser tabs: {observes}")
    require(observes[-1].get("screen") == "desktop", "the desktop was not asked for")
    window.click("screen-choice-browser")
    need(lambda f: ready(f) and screen(f)["current"] == "browser", "the dock did not switch back")

    take_over()
    window.click("screen-image")
    window.ids.key("b")
    need(lambda _: any(row.get("key") == 98 and not row["down"] for row in input_rows()),
         "second takeover did not forward input")
    hand_back()
    change_frame(4)
    sample("screen-handed-back", 4)
    require(all(row["allowed"] for row in input_rows()), "input was sent outside the viewer's lease")
    acquires = calls(log, "display.lease.acquire")
    require(len(acquires) == 2, "takeover cycle count changed")
    require(acquires[0]["params"]["viewer_id"] != acquires[1]["params"]["viewer_id"],
            "the next lease reused the detached stream's viewer identity")
    require(len(calls(log, "display.lease.release")) == 2, "each hand-back must finish its lease RPC")
    require(not calls(log, "display.thumbnail"), "streaming fell back to thumbnail polling")
    window.click("screen-close")


def journey(window, out, log):
    def need(condition, reason):
        try:
            return window.wait(condition, reason)
        except Exception as error:
            state = window.read()["state"]
            seen = {key: state.get(key) for key in ("draftFocused", "overlay", "nextPrompt", "sidebarSearch", "screen", "contextUse",
                                                    "session", "draft", "slash", "slashSkills", "running", "messages")}
            raise AssertionError(f"{reason}; observed {json.dumps(seen)[:6000]}") from error

    def shot(name, settle=0.3, park=True):
        if park:
            window.ids.move(0, 0)
        if settle:
            time.sleep(settle)
        frame = window.read()
        window.png(out / f"revive-{name}.png")
        (out / f"revive-{name}.json").write_text(json.dumps(
            {key: frame["state"].get(key) for key in ("nextPrompt", "sidebarSearch", "screen", "contextUse",
                                                      "pantheon", "session", "draft")},
            indent=2, sort_keys=True, default=str))
        return frame

    def inside(frame, inner, outer=None):
        left, top, right, bottom = apply_rect(frame["anchors"][inner])
        if outer is None:
            width, height = frame["viewport"]
            box = (0, 0, width, height)
        else:
            box = apply_rect(frame["anchors"][outer])
        require(left >= box[0] - 1 and right <= box[2] + 1 and top >= box[1] - 1 and bottom <= box[3] + 1,
                f"{inner} {(left, top, right, bottom)} overflows {outer or 'window'} {box}")

    def draft(frame):
        return frame["state"].get("draft") or ""

    def suggestion(frame):
        return (frame["state"].get("nextPrompt") or {}).get("suggestion")

    def pinned(frame, sid):
        rows = (frame["state"].get("pantheon") or {}).get("rows") or []
        return next((row["pinned"] for row in rows if row["id"] == sid), None)

    def send(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")
        need(lambda f: any(role == "user" and body == text for role, body in f["state"]["messages"]),
             f"{text!r} was not sent")

    def hover(name, settle=0.4):
        """Rest the pointer on a row so its hover actions paint (they are hidden otherwise)."""
        window.ids.move(0, 0)
        time.sleep(0.1)
        left, top, right, bottom = apply_rect(need(lambda f: name in f["anchors"], f"{name} not painted")
                                              ["anchors"][name])
        window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
        time.sleep(settle)

    # ── 1. Pin from the row's hover buttons ───────────────────────────────────────────────────
    from shell_acceptance import reveal_row
    reveal_row(window, f"stored:{CHAT}")
    window.click(f"stored:{CHAT}")
    need(lambda f: f["state"].get("session") == CHAT, "the synthetic chat did not open")
    hover(f"stored:{CHAT}")
    frame = need(lambda f: f"pin:{CHAT}" in f["anchors"], "the row's hover actions have no Pin")
    inside(frame, f"pin:{CHAT}", f"stored:{CHAT}")
    shot("pin-hover", settle=0, park=False)
    window.click(f"pin:{CHAT}")
    frame = need(lambda f: pinned(f, CHAT) is True and not f["state"]["motion"]["sidebarRows"], "Pin did not pin the chat")
    require("group-Pinned" not in frame["anchors"], "pinning a chat took it out of its group")
    shot("pinned")
    hover(f"stored:{CHAT}")
    window.click(f"pin:{CHAT}")
    need(lambda f: pinned(f, CHAT) is False, "Unpin did not unpin the chat")

    # ── 2. The predicted next prompt ──────────────────────────────────────────────────────────
    asked = len(calls(log, "session.suggest_next"))
    send("Summarise the synthetic notes")
    frame = need(lambda f: not f["state"]["running"] and suggestion(f) == GUESS, "no suggestion after the reply")
    require(len(calls(log, "session.suggest_next")) == asked + 1, "a reply must cost exactly one suggestion call")
    sent = calls(log, "session.suggest_next")[-1]["params"]
    require(set(sent) <= {"session_id", "after", "profile"} and sent["after"], f"suggest params were {sent}")
    require(draft(frame) == "", "the suggestion must never be written into the draft")
    window.click("draft")
    shot("suggestion")
    # A typed draft outranks it; emptying the draft brings it back.
    window.ids.type_ascii("x")
    window.state(draft="x")
    window.ids.key("BackSpace")
    window.state(draft="")
    # Tab takes it as an editable draft; nothing is sent.
    messages = len(window.read()["state"]["messages"])
    window.ids.key("Tab")
    frame = need(lambda f: draft(f) == GUESS, "Tab did not take the suggestion")
    require(len(frame["state"]["messages"]) == messages and not frame["state"]["running"],
            "taking a suggestion must not send it")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")
    # Opt out: no call after the next reply.
    window.click("sidebar-settings")
    window.click("settings-tab-1")
    window.click("setting-suggest-next")
    need(lambda f: (f["state"].get("nextPrompt") or {}).get("enabled") is False, "the opt-out did not stick")
    window.ids.key("Escape")
    need(lambda f: "draft" in f["anchors"] and "setting-suggest-next" not in f["anchors"], "Settings did not close")
    asked = len(calls(log, "session.suggest_next"))
    send("One more synthetic turn")
    need(lambda f: not f["state"]["running"], "the turn did not settle")
    time.sleep(0.5)
    require(len(calls(log, "session.suggest_next")) == asked, "opting out must stop the helper calls")
    require(suggestion(window.read()) is None, "an opted-out composer showed a suggestion")
    window.click("sidebar-settings")
    window.click("settings-tab-1")
    window.click("setting-suggest-next")
    need(lambda f: (f["state"].get("nextPrompt") or {}).get("enabled") is True, "turning it back on did not stick")
    window.ids.key("Escape")
    need(lambda f: "draft" in f["anchors"] and "setting-suggest-next" not in f["anchors"], "Settings did not close")
    # An owner without the method is asked once per connection.
    flag(log, "suggest-unknown")
    asked = len(calls(log, "session.suggest_next"))
    send("First turn on an older owner")
    need(lambda f: not f["state"]["running"], "the turn did not settle")
    send("Second turn on an older owner")
    need(lambda f: not f["state"]["running"], "the turn did not settle")
    time.sleep(0.5)
    require(len(calls(log, "session.suggest_next")) == asked + 1, "an unknown method must be asked only once")
    flag(log, "suggest-unknown", on=False)

    # ── 3. Built-in slash commands ────────────────────────────────────────────────────────────
    window.click("draft")
    window.ids.type_ascii("/sta")
    need(lambda f: "composer-slash-popover" in f["anchors"], "the command list did not open")
    shot("slash-commands")
    window.ids.key("Return")
    need(lambda f: draft(f) == "/status ", "Enter did not take the command")
    window.ids.key("Return")
    frame = need(lambda f: any(role == "tool" and "Synthetic status" in (text or "")
                               for role, text in f["state"]["messages"]), "/status showed no result")
    require(draft(frame) == "" and not frame["state"]["running"], "a command must not start a turn")
    require(not any(role == "user" and (text or "").startswith("/status") for role, text in frame["state"]["messages"]),
            "a command must not become a user message")
    def command(text):
        """A fully typed command stays listed first and runs with Enter, no completion step."""
        window.click("draft")
        window.ids.type_ascii(text)
        frame = need(lambda f: draft(f) == text and f["state"]["slash"]["answered"] == text,
                     f"the {text} lookup did not settle")
        require((frame["state"].get("slashSkills") or [])[:1] == [text.lstrip("/")],
                f"{text} must stay in the list, first")
        dispatched = len(calls(log, "command.dispatch"))
        window.ids.key("Return")
        need(lambda _: len(calls(log, "command.dispatch")) == dispatched + 1, f"Enter did not run {text}")

    command("/explain")
    need(lambda f: draft(f) == "Explain the last reply in two sentences", "/explain did not prefill the draft")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    command("/broken")
    # The draft reads "/broken" before Enter too, so the refusal notice is what proves the
    # text came back from the gateway's answer and is not the frame from before the send.
    need(lambda f: draft(f) == "/broken" and "composer-notice" in f["anchors"],
         "a refused command must give the typed text back")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    shot("slash-refused")
    check_slash_like_electron(window, need, require, draft, shot)
    check_new_starts_over_in_place(window, need, require, draft, send, shot)

    # ── 4. The composer's context meter ───────────────────────────────────────────────────────
    frame = need(lambda f: "composer-context" in f["anchors"], "no context meter beside Live voice")
    window.click("composer-context")
    frame = need(lambda f: "context-popover" in f["anchors"] and (f["state"].get("contextUse") or {}).get("inComposer"),
                 "the meter did not open its popover above the composer")
    frame = need(lambda f: (f["state"].get("contextUse") or {}).get("amount") and not (f["state"].get("contextUse") or {}).get("error"),
                 "the meter's popover shows no reading")
    inside(frame, "context-popover")
    _, _popover_top, _, popover_bottom = apply_rect(frame["anchors"]["context-popover"])
    _, meter_top, _, _ = apply_rect(frame["anchors"]["composer-context"])
    require(popover_bottom <= meter_top, "the popover must open above the meter, not over it")
    shot("context-meter")
    window.ids.key("Escape")
    window.click("draft")

    # ── 5. Sidebar search ─────────────────────────────────────────────────────────────────────
    window.click("sidebar-search")
    window.ids.type_ascii("synthetic")
    frame = need(lambda f: (f["state"].get("sidebarSearch") or {}).get("current")
                 and not (f["state"].get("sidebarSearch") or {}).get("loading")
                 and "group-Results" in f["anchors"], "search results did not replace the list")
    shot("search")
    window.ids.key("Escape")
    need(lambda f: (f["state"].get("sidebarSearch") or {}).get("query") == "" and "group-Results" not in f["anchors"],
         "Escape did not return to the list")

    # ── 6. Computer use ───────────────────────────────────────────────────────────────────────
    screen_journey(window, out, log, need, shot, inside)

    # ── 7. Settings → System: health, logs, and a restart that asks first ─────────────────────
    window.click("sidebar-settings")
    window.click("settings-tab-3")

    def into_sheet(name):
        for _ in range(40):
            frame = window.read()
            if name in frame["anchors"]:
                bottom = apply_rect(frame["anchors"][name])[3]
                if bottom <= frame["viewport"][1] * 0.84:
                    return frame
            width, height = frame["viewport"]
            window.ids.move_in_client(window.window, width // 2, height // 2)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, True, 0)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 5, False, 0)
            window.ids.lib.XFlush(window.ids.display)
            time.sleep(0.05)
        raise AssertionError(f"{name} never scrolled into Settings")

    into_sheet("system-recent-logs")
    window.click("system-recent-logs")
    need(lambda f: "system-logs" in f["anchors"], "Recent gateway logs showed nothing")
    into_sheet("system-restart")
    dispatched = len([c for c in calls(log, "command.dispatch") if c["params"].get("name") == "restart"])
    window.click("system-restart")
    frame = need(lambda f: "system-restart-confirm" in f["anchors"] and "system-restart-cancel" in f["anchors"],
                 "Restart Hermes did not ask first")
    shot("system", park=False)
    window.click("system-restart-cancel")
    need(lambda f: "system-restart-confirm" not in f["anchors"] and "system-restart" in f["anchors"],
         "Cancel did not take the question back")
    time.sleep(0.3)
    require(len([c for c in calls(log, "command.dispatch") if c["params"].get("name") == "restart"]) == dispatched,
            "an unconfirmed restart reached the gateway")
    window.click("system-restart")
    into_sheet("system-restart-confirm")
    window.click("system-restart-confirm")
    need(lambda f: "system-note" in f["anchors"] and
         len([c for c in calls(log, "command.dispatch") if c["params"].get("name") == "restart"]) == dispatched + 1,
         "Restart now did not send one restart request for the connected chat")
    # Force restart: asks first, names what it interrupts, Cancel sends nothing, confirm sends --force once.
    def forced():
        return [c for c in calls(log, "command.dispatch")
                if c["params"].get("name") == "restart" and c["params"].get("arg") == "--force"]
    into_sheet("system-force-restart")
    window.click("system-force-restart")
    need(lambda f: "system-force-restart-confirm" in f["anchors"] and "system-force-restart-cancel" in f["anchors"]
         and "system-force-restart-affected" in f["anchors"], "Force restart did not ask first or name the affected work")
    into_sheet("system-force-restart-affected")
    shot("system-force", park=False)
    window.click("system-force-restart-cancel")
    need(lambda f: "system-force-restart-confirm" not in f["anchors"], "Cancel did not take the force question back")
    time.sleep(0.3)
    require(not forced(), "an unconfirmed force restart reached the gateway")
    window.click("system-force-restart")
    into_sheet("system-force-restart-confirm")
    window.click("system-force-restart-confirm")
    need(lambda f: len(forced()) == 1, "Force restart now did not send one --force request")
    window.ids.key("Escape")
