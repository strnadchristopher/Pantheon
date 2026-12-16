"""PARITY_REVIVE_ONLY=1: the revive-ui features against the synthetic `revive_fixture.py` lane.

Real controls through XTest, probe state checked after each step, `revive-*.png` paired with
`revive-*.json`. Adversarial steps run beside the happy path: a typed draft outranks a suggestion,
opting out stops the helper calls, an owner without the method is asked once, a refusing command
keeps the typed text, closing the screen keeps a human's control, a stranger cannot hand back.
"""
import json
import time

from parity_driver import apply_rect, require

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

    window.ids.type_ascii("/st")
    need(lambda f: names(f)[:1] == ["status"], "the command list did not open")
    window.ids.key("Escape")
    need(lambda f: not names(f) and draft(f) == "/st", "Escape must close the list and keep the draft")
    window.ids.type_ascii("a")
    need(lambda f: names(f)[:1] == ["status"], "typing after Escape must reopen the list")
    clear()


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
    window.click(f"stored:{CHAT}")
    need(lambda f: f["state"].get("session") == CHAT, "the synthetic chat did not open")
    hover(f"stored:{CHAT}")
    frame = need(lambda f: f"pin:{CHAT}" in f["anchors"], "the row's hover actions have no Pin")
    inside(frame, f"pin:{CHAT}", f"stored:{CHAT}")
    shot("pin-hover", settle=0, park=False)
    window.click(f"pin:{CHAT}")
    need(lambda f: pinned(f, CHAT) is True and "group-Pinned" in f["anchors"], "Pin did not pin the chat")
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
        """Type `/name`, take it from the open list with Enter, then run it with Enter."""
        window.click("draft")
        window.ids.type_ascii(text)
        need(lambda f: "composer-slash-popover" in f["anchors"], f"{text} was not offered")
        window.ids.key("Return")
        need(lambda f: draft(f) == text + " ", f"Enter did not take {text}")
        window.ids.key("Return")

    command("/explain")
    need(lambda f: draft(f) == "Explain the last reply in two sentences", "/explain did not prefill the draft")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    command("/broken")
    need(lambda f: draft(f) == "/broken", "a refused command must give the typed text back")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    shot("slash-refused")
    check_slash_like_electron(window, need, require, draft, shot)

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
    need(lambda f: "screen-toggle" in f["anchors"], "no screen button in the header")
    window.click("screen-toggle")
    frame = need(lambda f: "screen-layer" in f["anchors"] and "screen-chat" in f["anchors"],
                 "the screen view did not open beside the chat")
    window.click("screen-start")
    need(lambda f: (f["state"].get("screen") or {}).get("running") and (f["state"].get("screen") or {}).get("frame"),
         "the started screen showed no frame")
    frame = shot("screen-agent")
    inside(frame, "screen-frame", "screen-layer")
    window.click("screen-take-over")
    need(lambda f: (f["state"].get("screen") or {}).get("holder") == "human"
         and (f["state"].get("screen") or {}).get("mine"), "Take over did not take the lease")
    acquired = calls(log, "display.lease.acquire")[-1]["params"]
    observed = calls(log, "display.observe")
    require(observed and acquired.get("viewer_id", "").startswith("viewer-"), "take over used no minted viewer id")
    shot("screen-human")
    # Closing keeps control: only Hand back gives it away.
    window.ids.key("Escape")
    need(lambda f: "screen-layer" not in f["anchors"], "Escape did not close the screen view")
    require(not calls(log, "display.lease.release"), "closing the view released the lease")
    window.click("screen-toggle")
    window.click("screen-hand-back")
    need(lambda f: (f["state"].get("screen") or {}).get("holder") == "agent", "Hand back did not return control")
    shot("screen-handed-back")
    window.click("screen-close")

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
