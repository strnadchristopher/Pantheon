"""PARITY_STUDIO_ONLY=1. Real XTest events and synthetic gateway receipts."""
import json
import time

from parity_driver import apply_rect, require
from r5_acceptance import hover


def journey(window, out, log):
    from shell_acceptance import set_appearance

    def capture(name):
        window.png(out / f"studio-{name}.png")
        (out / f"studio-{name}.json").write_text(json.dumps(window.read(), indent=1))

    def dispatches():
        calls = log.with_name("composer-calls.jsonl").read_text().splitlines()
        return [json.loads(line) for line in calls if line.strip()]

    def sent(count, provider):
        frame = window.wait(lambda f: f["state"]["acceptedSends"] == count
                            and not f["state"]["running"] and not f["state"]["refreshing"],
                            "admission did not settle")
        calls = [c for c in dispatches() if c["method"] == "prompt.submit"]
        require(len(calls) == count, "duplicate or missing admission")
        last = calls[-1]
        require((last["provider"], last["model"], last["reasoning"]) ==
                (provider, "claude-opus-5-5", "xhigh"), f"wrong dispatch {last}")
        require(frame["state"]["composerProvider"] == provider, "UI diverged from dispatch")

    def draft(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text, draftFocused=True)

    key = window.ids.key
    window.wait(lambda f: f["state"]["catalogCached"], "catalog absent")
    set_appearance(window, "Dark", True)
    window.click("send")
    window.state(acceptedSends=0)
    capture("empty")
    draft("First studio message")
    key("d", "Control_L")
    window.wait(lambda f: "show-sidebar" in f["anchors"], "left sidebar stayed open")
    key("d", "Control_L")
    window.wait(lambda f: "sidebar-settings" in f["anchors"], "sidebar did not return")
    key("d", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-panel" in f["anchors"], "right sidebar stayed closed")
    key("d", "Control_L", "Shift_L")
    window.wait(lambda f: "rightbar-toggle" in f["anchors"], "right sidebar did not close")
    window.click("draft")
    key("p", "Control_L")
    window.state(overlay="palette", paletteFocused=True)
    key("Up")
    frame = window.wait(lambda f: f["state"]["paletteIndex"] > 8 and
                        "palette-selected" in f["anchors"], "palette failed to wrap")
    rect = apply_rect(frame["anchors"]["palette-selected"])
    sheet = apply_rect(frame["anchors"]["palette"])
    require(sheet[1] < rect[1] and rect[3] <= sheet[3], "selected command outside sheet")
    window.ids.type_ascii("sidebar")
    window.state(paletteIndex=0)
    key("Down")
    window.state(paletteIndex=1, paletteFocused=True)
    capture("palette")
    key("Up")
    key("Escape")
    window.state(overlay=None, draftFocused=True, draft="First studio message")
    key("p", "Control_L")
    window.ids.type_ascii("settings")
    key("Return")
    window.state(overlay="appearance", settingsTab=0)
    capture("appearance")
    for index in range(1, 5):
        key("Right")
        window.state(settingsTab=index)
        capture(f"settings-{index}")
    key("Escape")
    window.state(draftFocused=True)
    window.click("model-pill")
    window.state(overlay="model-picker")
    capture("models")
    key("Up")
    window.wait(lambda f: "model-selected" in f["anchors"] and
                apply_rect(f["anchors"]["model-selected"])[3] < f["viewport"][1],
                "keyboard selection lost on scroll")
    key("Down")
    window.ids.type_ascii("opus")
    window.wait(lambda f: "star-0" in f["anchors"], "shared model missing")
    key("f", "Control_L", "Shift_L")
    window.state(favorites=["claude-opus-5-5"])
    key("f", "Control_L", "Shift_L")
    window.state(favorites=[])
    window.click("star-0")
    window.state(favorites=["claude-opus-5-5"], overlay="model-picker")
    key("Return")
    window.state(composerModel="claude-opus-5-5", subscriptionPinned=False, draftFocused=True)
    window.click("model-pill")
    frame = window.wait(lambda f: "model-option-Claude Opus 5.5" in f["anchors"], "favorite absent")
    require(apply_rect(frame["anchors"]["model-option-Claude Opus 5.5"])[1] <
            apply_rect(frame["anchors"]["model-option-Mock Model"])[1], "favorite not first")
    tops = {k: apply_rect(v)[1] for k, v in frame["anchors"].items() if k.startswith("model-section-")}
    require(tops.get("model-section-Favorites", 1e9) < tops.get("model-section-Favorites/Claude", -1)
            < apply_rect(frame["anchors"]["model-option-Claude Opus 5.5"])[1]
            < tops.get("model-section-Mock", -1),
            f"favorites are not grouped by provider: {tops}")
    capture("favorite")
    key("Escape")
    window.click("subscription")
    window.wait(lambda f: "subscription-2" in f["anchors"], "eligible subscriptions absent")
    require("subscription-3" not in window.read()["anchors"], "restricted subscription visible")
    capture("subscriptions")
    key("Escape")
    window.state(draftFocused=True)
    left, top, right, bottom = apply_rect(window.read()["anchors"]["composer-effort-track"])
    y = round((top + bottom) / 2)
    window.ids.move_in_client(window.window, round(left + 14), y)
    window.ids.button(True)
    try:
        window.ids.move_in_client(window.window, round((left + right) / 2), y)
        time.sleep(.08)
        capture("drag")
    finally:
        window.ids.button(False)
    key("Home")
    window.state(effort="low")
    key("End")
    window.state(effort="xhigh")
    key("Escape")
    window.state(draftFocused=True)
    capture("armed")
    hover(window, "send", settle=.15)
    capture("hover")
    window.ids.button(True)
    try:
        time.sleep(.06)
        capture("press")
    finally:
        # Only an accepted receipt can paint this deterministic interaction frame.
        window.observe.with_suffix(".strike-ms").write_text("48")
        window.ids.button(False)
    sent(1, "claude-1")
    capture("release")
    window.observe.with_suffix(".strike-ms").unlink()
    create = next(c for c in dispatches() if c["method"] == "session.create")
    require(create["provider"] == "claude-1" and create["reasoning"] == "xhigh", "bad create")
    log.with_name("studio-swap").touch()
    log.with_name("composer-model-fail").touch()
    draft("Keep this if switching fails")
    key("Return")
    window.wait(lambda f: "composer-send-failed" in f["anchors"], "failed switch lost draft")
    window.state(acceptedSends=1, composerProvider="claude-1", routing=False)
    require(len([c for c in dispatches() if c["method"] == "prompt.submit"]) == 1,
            "sent on the old subscription despite switch refusal")
    capture("rollback")
    window.click("composer-send-edit")
    window.state(draft="Keep this if switching fails")
    key("Return")
    sent(2, "claude-max")
    calls = dispatches()
    methods = [c["method"] for c in calls if c["method"] in
               ("fork.subscriptions", "session.mutate", "prompt.submit")]
    require(methods[-3:] == ["fork.subscriptions", "session.mutate", "prompt.submit"],
            "send did not wait for fresh quota and switch")
    window.click("subscription")
    window.click("subscription-2")
    window.state(subscriptionPinned=True, composerProvider="claude-1", effortSaving=False)
    draft("Respect manual pin")
    key("Return")
    sent(3, "claude-1")
    session = window.read()["state"]["session"]
    key("w", "Control_L")
    window.state(session=None)
    window.click("model-pill")
    window.ids.type_ascii("solo")
    window.wait(lambda f: "model-option-Claude Solo" in f["anchors"], "singleton missing")
    key("Return")
    frame = window.state(composerModel="claude-solo", composerProvider="claude-1")
    require("subscription" not in frame["anchors"], "singleton showed a redundant subscription")
    capture("singleton")
    key("w", "Control_L")
    window.state(composerModel=None)
    window.click("stored:" + session)
    window.state(session=session, subscriptionPinned=True, composerProvider="claude-1", refreshing=False)
    capture("restored")
    # The pinned seat cannot run the chat's model any more: the gateway moves the chat to one that
    # can before the send, and the composer follows with one quiet line.
    log.with_name("studio-seat-move").touch()
    draft("Keep going on whichever seat runs it")
    key("Return")
    window.wait(lambda f: "composer-notice" in f["anchors"] and f["state"]["composerProvider"] == "claude-max"
                and not f["state"]["running"], "the seat move was not followed or not said")
    capture("seat-moved-wide")
    window.resize("narrow")
    window.wait(lambda f: "composer-notice" in f["anchors"], "the seat move line did not survive the resize")
    capture("seat-moved-narrow")
    window.resize("wide")
    set_appearance(window, "Light", False)
    draft("Bright and muted text at Extra high")
    capture("light")
    window.resize("narrow")
    # Restoring the pinned chat already left a blank tile alongside it.
    window.state(tabs=2, session=session)
    window.click("layout-columns")
    if window.read()["state"]["flipped"]:
        window.click("flip")
    window.state(composerModel="claude-opus-5-5")
    time.sleep(.3)
    anchors = window.read()["anchors"]
    boxes = [apply_rect(anchors[n]) for n in
             ("model-pill", "composer-effort", "subscription", "send", "composer-attach")]
    for i, a in enumerate(boxes):
        for b in boxes[i + 1:]:
            require(a[2] <= b[0] or b[2] <= a[0] or a[3] <= b[1] or b[3] <= a[1],
                    "narrow composer controls overlap")
    capture("narrow")
