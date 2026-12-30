"""Scrollbar journey (`PARITY_SCROLLBAR_ONLY=1`), synthetic only.

One shared scrollbar on every scroller, driven with a real pointer: a 240-row chat opened at its
tail, Oracle's conversation and its thread activity, the sidebar, Settings, and a
file whose lines run wide. The thumb is dragged end to end and stays under the pointer, a press on
the track moves a page, the wheel still scrolls, and nothing in the view moves when the bar wakes.
Then each surface is shot in dark and light.
"""
import json
import time

from chat_files_acceptance import OUT, dismiss, opened
from oracle_attention_acceptance import back_on_oracle
from parity_driver import apply_rect, require
from shell_acceptance import reset_journey_chat, reveal_row, set_appearance
from transcript_fixture import LONG_CHAT, LONG_CHAT_ROWS

CHAT = "transcript-scroll"
THUMB_MIN = 28


def find(frame, name):
    """The painted bar whose id starts with `name`."""
    key = next((key for key in frame["anchors"] if key.startswith(f"scrollbar/{name}")), None)
    if key is None:
        return None
    anchor = frame["anchors"][key]
    return {**anchor["text"], "thumb": apply_rect(anchor), "view": [v / 64 for v in anchor["text"]["bounds"]]}


def bar(window, name, accept=lambda _: True, reason="did not paint its scrollbar"):
    frame = window.wait(lambda f: find(f, name) is not None and accept(find(f, name)), f"{name} {reason}")
    return find(frame, name)


def fraction(state):
    return state["offset"] / (state["content"] - state["viewport"])


def middle(state):
    left, top, right, bottom = state["thumb"]
    return (left + right) / 2, (top + bottom) / 2


def move(window, x, y):
    window.ids.move_in_client(window.window, round(x), round(y))


def rest(window):
    move(window, 3, 3)
    time.sleep(1.2)  # past the thumb's wake


def drag(window, name, to, axis=1):
    """Hold the thumb and pull it to the client coordinate `to`; the state while it is held."""
    # A view that is still filling in moves its thumb from under the pointer.
    x, y = middle(bar(window, name))
    for _ in range(20):
        time.sleep(0.15)
        was, (x, y) = (x, y), middle(bar(window, name))
        if was == (x, y):
            break
    move(window, x, y)
    before = bar(window, name, lambda b: b["near"], "did not notice the pointer")
    window.ids.button(True)
    bar(window, name, lambda b: b["held"], f"did not take the press at {x}, {y} on {before}")
    start = (x, y)[axis]
    for step in range(1, 9):
        at = start + (to - start) * step / 8
        move(window, *((x, at) if axis else (at, y)))
        time.sleep(0.03)
    time.sleep(0.2)
    held = bar(window, name, lambda b: b["held"], "let go of the thumb")
    window.ids.button(False)
    bar(window, name, lambda b: not b["held"], "kept the thumb after the release")
    return held


def check_drag(window, name):
    """End to end, then the middle, with the thumb under the pointer."""
    state = bar(window, name)
    top, bottom = state["view"][1], state["view"][3]
    require(state["thumb"][3] - state["thumb"][1] >= THUMB_MIN - 1, f"{name}: the thumb is too small: {state}")
    require(state["thumb"][2] <= state["view"][2] and state["thumb"][0] >= state["view"][2] - 10,
            f"{name}: the thumb is not on the edge: {state}")
    drag(window, name, bottom + 40)
    bar(window, name, lambda b: fraction(b) > 0.99, "did not reach the end")
    drag(window, name, top - 40)
    bar(window, name, lambda b: b["offset"] < 1, "did not reach the start")
    target = (top + bottom) / 2
    held = drag(window, name, target)
    require(abs(middle(held)[1] - target) <= 3, f"{name}: the thumb left the pointer: {middle(held)} against {target}")
    require(0.4 < fraction(held) < 0.6, f"{name}: halfway down the track is not halfway: {fraction(held)}")


def check_track(window, name, exact=True):
    """A press above, then below, the thumb moves a page."""
    before = bar(window, name)
    x = middle(before)[0]
    move(window, x, before["view"][1] + 6)
    window.ids.button(True)
    window.ids.button(False)
    up = bar(window, name, lambda b: b["offset"] < before["offset"] - 1, "ignored a press above the thumb")
    if exact:
        page = min(before["viewport"] * 0.9, before["offset"])
        require(abs(before["offset"] - up["offset"] - page) <= 2, f"{name}: a press did not move a page: {before} {up}")
    move(window, x, up["view"][3] - 6)
    window.ids.button(True)
    window.ids.button(False)
    bar(window, name, lambda b: b["offset"] > up["offset"] + 1, "ignored a press below the thumb")


def check_wheel(window, name):
    before = bar(window, name)
    left, top, right, bottom = before["view"]
    move(window, (left + right) / 2, (top + bottom) / 2)
    button = 4 if fraction(before) > 0.5 else 5
    for _ in range(3):
        window.ids.button(True, button)
        window.ids.button(False, button)
        time.sleep(0.03)
    after = bar(window, name, lambda b: b["awake"] and b["offset"] != before["offset"], "did not wake with the wheel")
    bar(window, name, lambda b: not b["awake"], "did not go quiet after the wheel")
    return after


def check_still(window, name, watched):
    """Waking the bar moves nothing: every watched anchor keeps its place."""
    rest(window)
    frame = window.read()
    quiet = {key: frame["anchors"][key]["rect"] for key in watched(frame)}
    require(quiet, f"{name}: nothing to compare")
    move(window, *middle(find(frame, name)))
    bar(window, name, lambda b: b["near"], "did not notice the pointer")
    time.sleep(0.2)
    frame = window.read()
    moved = {key: (at, frame["anchors"].get(key, {}).get("rect")) for key, at in quiet.items()
             if frame["anchors"].get(key, {}).get("rect") != at}
    require(not moved, f"{name}: the scrollbar moved the layout: {moved}")
    rest(window)


def open_chat(window, session):
    """The chat alone in the window."""
    reset_journey_chat(window)
    if bar(window, "session-rows")["offset"] > 1:
        drag(window, "session-rows", bar(window, "session-rows")["view"][1] - 40)
    reveal_row(window, f"stored:{session}")
    window.click(f"stored:{session}")
    window.wait(lambda f: f["state"].get("session") == session and "transcript-viewport" in f["anchors"],
                f"{session} did not open")


def shot(window, out, name, near=None):
    rest(window)
    if near:
        move(window, *middle(bar(window, near)))
        time.sleep(0.3)
    window.png(out / f"scrollbar-{name}.png")
    (out / f"scrollbar-{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


def transcript_anchors(frame):
    return [key for key in frame["anchors"] if key.startswith(("transcript", "message")) or key == "draft"]


def check_file(window, out):
    """A file with a line wider than the view scrolls sideways under its own bar."""
    open_chat(window, "chat-files")
    opened(window, 1, preview="python")
    name = "file-viewer-scroll-1"
    state = bar(window, name)
    require(state["offset"] == 0, f"the file did not open at its left edge: {state}")
    drag(window, name, state["view"][2] + 40, axis=0)
    bar(window, name, lambda b: fraction(b) > 0.99, "did not reach the end of the line")
    shot(window, out, "file-wide", name)
    dismiss(window)


def settings_open(window):
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    time.sleep(0.4)
    require(find(window.read(), "overlay-content") is None, "Settings fits the window, yet it shows a scrollbar")
    window.runner.contract["viewports"]["short"] = [1024, 620]
    window.resize("short")
    bar(window, "overlay-content")


def settings_close(window):
    window.ids.key("Escape")
    window.ready()
    window.resize("wide")


def tool_open(window):
    open_chat(window, "transcript-terminal")
    if "transcript-tool-body/terminal" not in window.read()["anchors"]:
        window.click("tool-line/1")
    window.wait(lambda f: "transcript-tool-body/terminal" in f["anchors"], "the tool output did not open")
    time.sleep(0.4)


def oracle_open(window):
    if not window.read()["state"]["home"]:
        window.click("noah-home")
    window.wait(back_on_oracle, "Oracle did not open with its thread activity")


def surfaces(window, out, look):
    open_chat(window, LONG_CHAT)
    drag(window, CHAT, sum(bar(window, CHAT)["view"][1::2]) / 2)
    shot(window, out, f"chat-{look}")
    shot(window, out, f"chat-near-{look}", CHAT)
    tool_open(window)
    shot(window, out, f"code-{look}")
    oracle_open(window)
    shot(window, out, f"oracle-{look}", CHAT)
    shot(window, out, f"activity-{look}", "attention-list")
    shot(window, out, f"sidebar-{look}", "session-rows")
    settings_open(window)
    shot(window, out, f"settings-{look}", "overlay-content")
    settings_close(window)


def journey(window, out, log):
    OUT[0] = out
    window.resize("wide")
    set_appearance(window)
    open_chat(window, LONG_CHAT)
    state = bar(window, CHAT, lambda b: b["rows"] >= LONG_CHAT_ROWS, "does not count the whole chat")
    require(fraction(state) > 0.99, f"the chat did not open at its tail: {state}")
    # Only the tail has been measured, yet the bar knows there is a long way up.
    require(state["content"] > 20 * state["viewport"], f"the bar only counts what was drawn: {state}")
    check_still(window, CHAT, transcript_anchors)
    check_drag(window, CHAT)
    check_track(window, CHAT, exact=False)
    check_wheel(window, CHAT)
    drag(window, CHAT, bar(window, CHAT)["view"][3] + 40)
    bar(window, CHAT, lambda b: fraction(b) > 0.99, "did not return to the tail")

    check_drag(window, "session-rows")
    check_track(window, "session-rows")
    check_wheel(window, "session-rows")
    drag(window, "session-rows", bar(window, "session-rows")["view"][1] - 40)

    tool_open(window)
    # Tool output has no scroller of its own, so the wheel always moves the chat.
    inner = [key for key in window.read()["anchors"] if key.startswith("scrollbar/") and key.endswith("-body")]
    require(not inner, f"tool output scrolls inside the chat: {inner}")

    check_file(window, out)

    oracle_open(window)
    check_drag(window, CHAT)
    check_still(window, "attention-list", lambda f: [k for k in f["anchors"] if k.startswith("attention-")])
    check_drag(window, "attention-list")
    check_track(window, "attention-list")
    check_wheel(window, "attention-list")

    settings_open(window)
    check_drag(window, "overlay-content")
    check_track(window, "overlay-content")
    settings_close(window)

    surfaces(window, out, "dark")
    set_appearance(window, "Light", False)
    surfaces(window, out, "light")
    set_appearance(window)
    reset_journey_chat(window)
    print("Scrollbar journey passed", flush=True)
