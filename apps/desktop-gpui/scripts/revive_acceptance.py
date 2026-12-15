"""PARITY_REVIVE_ONLY=1: the sidebar's Pin and the composer's next prompt against the synthetic
`revive_fixture.py` lane.

Real controls through XTest, probe state checked after each step, `revive-*.png` paired with
`revive-*.json`. Adversarial steps run beside the happy path: a typed draft outranks a suggestion,
opting out stops the helper calls, an owner without the method is asked once.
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


def journey(window, out, log):
    def need(condition, reason):
        try:
            return window.wait(condition, reason)
        except Exception as error:
            state = window.read()["state"]
            seen = {key: state.get(key) for key in ("draftFocused", "overlay", "nextPrompt", "sidebarSearch", "screen", "contextUse",
                                                    "session", "draft", "running", "messages")}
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
