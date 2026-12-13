"""XTest journey for the native session canvas on the private shell display."""
import json
import subprocess
import time

from fixture import (
    CANVAS_BOARD, CANVAS_BOARD_ID, CANVAS_BOT, CANVAS_CHAT, CANVAS_CODE, CANVAS_DENIED,
    CANVAS_HISTORY, CANVAS_HISTORY_TEXT, CANVAS_LITERAL, CANVAS_MEDIA, CANVAS_PROMPT, CANVAS_PROSE,
    CANVAS_TAIL, CANVAS_USER,
)
from parity_driver import apply_rect, require
from transcript_acceptance import wheel


def shot(window, out, name):
    path = out / f"session-canvas-{name}.png"
    frame = window.read()
    window.png(path)
    path.with_suffix(".json").write_text(json.dumps(frame, indent=2), encoding="utf-8")
    return path


def rect(frame, name):
    return apply_rect(frame["anchors"][name])


def text_anchor(frame, text):
    return next((name for name, anchor in frame["anchors"].items()
                 if name.startswith("transcript-text/")
                 and (anchor.get("text") or {}).get("value") == text), None)


def visible(frame, name):
    if not name or name not in frame["anchors"]:
        return False
    left, top, right, bottom = rect(frame, name)
    vl, vt, vr, vb = rect(frame, "transcript-viewport")
    return max(left, vl) < min(right, vr) and max(top, vt) < min(bottom, vb)


def wait_text(window, text):
    frame = window.wait(lambda f: visible(f, text_anchor(f, text)), f"missing visible text: {text}")
    return frame, text_anchor(frame, text)


def open_chat(window, session):
    window.click("stored:" + session, from_edge=(18, 18))
    return window.state(session=session, refreshing=False)


def close_button(frame, header):
    left, top, right, bottom = rect(frame, header)
    return next(name for name in frame["anchors"] if name.startswith("tile-close-")
                and left <= rect(frame, name)[0] <= right and top <= rect(frame, name)[1] <= bottom)


def check_pane_width(frame):
    left, _, right, _ = rect(frame, "chat")
    for name in ("transcript-viewport", "composer"):
        nl, _, nr, _ = rect(frame, name)
        require(left - 1 <= nl <= left + 18 and right - 18 <= nr <= right + 1,
                f"{name} does not fit its pane: {rect(frame, name)} within {left, right}")
    text = text_anchor(frame, CANVAS_PROSE)
    xl, _, xr, _ = rect(frame, text)
    require(left <= xl <= left + 38 and right - 38 <= xr <= right,
            f"formatted prose does not use the available width: {xl, xr} within {left, right}")


def drag_and_copy(window, out, bot_identity):
    frame, user = wait_text(window, CANVAS_USER)
    code = text_anchor(frame, CANVAS_CODE)
    require(visible(frame, code), "assistant code is outside the split transcript")
    first = frame["anchors"][user]["text"]["lineRects"][0]
    last = frame["anchors"][code]["text"]["lineRects"][-1]
    start = (round(first[0] / 64 + 1), round((first[1] + first[3]) / 128))
    end = (round(last[2] / 64 + 8), round((last[1] + last[3]) / 128))
    expected = f"{CANVAS_USER}\n\n{CANVAS_PROSE}\n\n{CANVAS_CODE}"
    window.click(bot_identity)
    window.state(session=CANVAS_BOT)
    window.click("draft")
    window.state(draftFocused=True)
    window.ids.move_in_client(window.window, *start)
    window.ids.button(True)
    try:
        window.wait(lambda f: f["state"]["session"] == CANVAS_CHAT
                    and f["state"]["transcriptSelection"]["focused"]
                    and not f["state"]["draftFocused"], "text press did not focus the transcript")
        for step in range(1, 9):
            window.ids.move_in_client(window.window, *(round(a + (b - a) * step / 8)
                                                      for a, b in zip(start, end)))
        window.wait(lambda f: f["state"]["transcriptSelection"]["text"] == expected,
                    "drag did not select the user prompt, formatted reply and code")
    finally:
        window.ids.button(False)
    shot(window, out, "selection")
    window.ids.key("c", "Control_L")
    window.click("draft")
    window.ids.key("v", "Control_L")
    window.state(draft=expected, draftFocused=True)
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")


def image_pixels(path, frame, image):
    left, top, right, bottom = rect(frame, image)
    # The fixture photo has a pale green interior and a dark green outer ring.
    # Sample two real compositor pixels away from the caption and rounded edge.
    def sample(x, y):
        return subprocess.check_output(
            ["magick", str(path), "-crop", f"1x1+{round(x)}+{round(y)}",
             "+repage", "-depth", "8", "RGB:-"], timeout=10,
        )
    outer = sample(left + (right - left) / 2, top + 10)
    inner = sample(left + (right - left) * .78, top + (bottom - top) / 2)
    require(len(outer) == len(inner) == 3 and inner[1] > outer[1] + 55 and inner[1] > inner[0] + 15,
            f"the gateway image pixels were not composited: {list(outer)}, {list(inner)}")


def show_image(window, out, log):
    def image_anchor(f):
        return next((name for name in f["anchors"] if name.startswith("media-image/")
                     and visible(f, name)), None)

    gate = log.with_name("session-canvas-live.hold")
    gate.touch()
    try:
        window.click("draft")
        window.ids.type_ascii(CANVAS_PROMPT)
        window.ids.key("Return")
        frame = window.wait(lambda f: f["state"]["running"] and image_anchor(f),
                            "no gateway image painted during the live reply")
        image_pixels(shot(window, out, "live-image"), frame, image_anchor(frame))
    finally:
        gate.unlink(missing_ok=True)
    window.wait(lambda f: not f["state"]["running"] and not f["state"]["refreshing"]
                and any(CANVAS_LITERAL in body for _, body in f["state"]["messages"]),
                "live media turn did not settle into stored history")
    window.ids.key("w", "Control_L", "Alt_L")
    window.state(session=None, tabs=1)
    open_chat(window, CANVAS_CHAT)
    frame = window.wait(lambda f: image_anchor(f) and any(n.startswith("media-fallback/")
                        for n in f["anchors"]) and text_anchor(f, CANVAS_LITERAL),
                        "stored media, unavailable file and literal code did not render together")
    after = text_anchor(frame, "The preview is followed by these notes.")
    fallback = next(n for n in frame["anchors"] if n.startswith("media-fallback/"))
    code = text_anchor(frame, CANVAS_LITERAL)
    require(rect(frame, image_anchor(frame))[3] <= rect(frame, after)[1]
            < rect(frame, fallback)[1] < rect(frame, code)[1],
            "stored media interrupted the authored order")
    image_pixels(shot(window, out, "history-image"), frame, image_anchor(frame))
    reads = [json.loads(line) for line in log.with_name("session-canvas-media.jsonl").read_text().splitlines()]
    require(all(r["session_id"] == CANVAS_CHAT and r["path"] in (CANVAS_MEDIA, CANVAS_DENIED)
                for r in reads)
            and {r["running"] for r in reads if r["path"] == CANVAS_MEDIA} == {True, False}
            and any(r["path"] == CANVAS_DENIED for r in reads),
            f"unexpected gateway media requests: {reads}")


def scroll_board_input(window):
    prefix = "editor-state/board-editor/"
    frame = window.wait(lambda f: any(n.startswith(prefix) and visible(f, n) for n in f["anchors"]),
                        "the multiline board input did not paint")
    name = next(n for n in frame["anchors"] if n.startswith(prefix))

    def offset(f):
        return f["anchors"][name]["text"]["scroll"]

    frame = window.wait(lambda f: name in f["anchors"]
                        and abs(round((rect(f, name)[3] - rect(f, name)[1]) * 64) - 288 * 64) <= 1,
                        "the multiline board input did not reach its scrollable height")
    left, top, right, bottom = rect(frame, name)
    height = round((bottom - top) * 64)
    maximum = frame["anchors"][name]["text"]["contentHeight"] - height
    require(maximum > 0, "fixture board input has no overflow")
    _, vt, _, vb = rect(frame, "transcript-viewport")
    require(min(bottom, vb) - max(top, vt) > 16, "multiline input is clipped out of the transcript")
    window.ids.move_in_client(window.window, round((left + right) / 2), round((max(top, vt) + min(bottom, vb)) / 2))
    for _ in range(32):
        frame = window.read()
        if offset(frame) == 0:
            break
        wheel(window, 1)
    else:
        raise RuntimeError("could not reach the top of the board input")
    # Finish the preceding upward wheel batch before measuring a downward tick.
    # The list can still settle a few pixels toward the top after the editor hits 0.
    for _ in range(12):
        board = rect(frame, "plugin-block")
        time.sleep(.10)
        frame = window.read()
        if rect(frame, "plugin-block") == board and offset(frame) == 0:
            break
    else:
        raise RuntimeError("board did not settle before the editor scroll")
    # Scroll displacement moves both origins. The virtualized board's lower
    # boundary can remeasure while its top and the input stay fixed.
    def stationary(f):
        return rect(f, "plugin-block")[:3] == board[:3] and rect(f, name)[1] == editor_top

    editor_top = rect(frame, name)[1]
    wheel(window, 1, up=False)
    frame = window.wait(lambda f: name in f["anchors"] and offset(f) > 0, "wheel did not scroll the input")
    require(stationary(frame),
            f"wheel scrolled the input and transcript together: {board} -> {rect(frame, 'plugin-block')}, offset={offset(frame)}")
    for _ in range(32):
        if offset(frame) >= maximum - 1:
            break
        previous = offset(frame)
        wheel(window, 1, up=False)
        frame = window.wait(lambda f: name in f["anchors"] and offset(f) > previous,
                            "input wheel tick was not consumed before the edge")
        require(stationary(frame), "transcript moved before the input reached its edge")
    else:
        raise RuntimeError("could not reach the bottom of the board input")
    wheel(window, 1, up=False)
    return window.wait(lambda f: "plugin-block" in f["anchors"] and rect(f, "plugin-block")[1] < board[1],
                       "wheel did not pass the input's edge to the transcript")


def scroll_board(window, out):
    blank = next(name for name in window.read()["anchors"] if name.startswith("tile-close-"))
    open_chat(window, CANVAS_BOARD)
    window.click(blank)
    window.state(session=CANVAS_BOARD, tabs=1)
    frame = window.wait(lambda f: "plugin-block" in f["anchors"] and any(
        v["plugin"] == "hermes-genui" and v["resource"] == CANVAS_BOARD_ID and v["session"] == CANVAS_BOARD
        and not v["loading"] and not v["error"] for v in f["state"]["nativePlugins"]),
        "the transcript's scoped GenUI board did not load")

    def point_in_board(f):
        _, top, right, bottom = rect(f, "plugin-block")
        _, vt, _, vb = rect(f, "transcript-viewport")
        lo, hi = max(top, vt), min(bottom, vb)
        require(hi - lo > 16, "no visible board surface under the pointer")
        return round(right - 5), round((lo + hi) / 2)

    board_left, _, board_right, _ = rect(frame, "plugin-block")
    left, _, right, _ = rect(frame, "transcript-viewport")
    require(left <= board_left <= left + 38 and right - 38 <= board_right <= right,
            "the GenUI sheet does not fill the transcript gutters")
    require(rect(frame, "plugin-block")[3] - rect(frame, "plugin-block")[1]
            > rect(frame, "transcript-viewport")[3] - rect(frame, "transcript-viewport")[1],
            "fixture did not paint a board taller than the transcript viewport")
    window.ids.move_in_client(window.window, *point_in_board(frame))
    for _ in range(28):
        wheel(window, 4, up=True)
        frame = window.read()
        if rect(frame, "plugin-block")[1] >= rect(frame, "transcript-viewport")[1]:
            break
    else:
        raise RuntimeError("wheel over the board did not reach its top")
    require(not visible(frame, text_anchor(frame, CANVAS_TAIL)), "below-board prose was already visible")
    shot(window, out, "board-top")
    frame = scroll_board_input(window)
    for _ in range(28):
        window.ids.move_in_client(window.window, *point_in_board(frame))
        wheel(window, 4, up=False)
        frame = window.read()
        if visible(frame, text_anchor(frame, CANVAS_TAIL)):
            break
    else:
        raise RuntimeError("wheel over the board never reached the transcript below it")
    shot(window, out, "below-board")


def copy_virtualized_history(window):
    open_chat(window, CANVAS_HISTORY)
    frame, tail = wait_text(window, CANVAS_HISTORY_TEXT[-1])
    middle = CANVAS_HISTORY_TEXT[len(CANVAS_HISTORY_TEXT) // 2].split("\n\n")[0]
    require(text_anchor(frame, middle) is None, "middle history row was not virtualized at the tail")
    line = frame["anchors"][tail]["text"]["lineRects"][0]
    window.ids.move_in_client(window.window, round(line[2] / 64 + 8), round((line[1] + line[3]) / 128))
    window.ids.button(True)
    window.ids.button(False)
    window.wait(lambda f: f["state"]["transcriptSelection"]["focused"], "history selection did not start")

    left, top, right, bottom = rect(frame, "transcript-viewport")
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(35):
        wheel(window, 24)
        frame = window.read()
        head = text_anchor(frame, CANVAS_HISTORY_TEXT[0])
        if visible(frame, head):
            break
    else:
        raise RuntimeError("history head did not come into view")
    # Drain the last batch of wheel events before aiming at a virtualized row.
    for _ in range(12):
        position = frame["anchors"][head]["text"]["lineRects"][0]
        time.sleep(.12)
        frame, head = wait_text(window, CANVAS_HISTORY_TEXT[0])
        if frame["anchors"][head]["text"]["lineRects"][0] == position:
            break
    else:
        raise RuntimeError("history head did not settle before shift-click")
    require(text_anchor(frame, middle) is None, "middle history row was not virtualized at the head")
    line = frame["anchors"][head]["text"]["lineRects"][0]
    window.ids.move_in_client(window.window, round(line[0] / 64 + 1), round((line[1] + line[3]) / 128))
    shift = window.ids.lib.XKeysymToKeycode(window.ids.display, window.ids.lib.XStringToKeysym(b"Shift_L"))
    window.ids.xtest.XTestFakeKeyEvent(window.ids.display, shift, True, 0)
    try:
        window.ids.button(True)
        window.ids.button(False)
    finally:
        window.ids.xtest.XTestFakeKeyEvent(window.ids.display, shift, False, 0)
        window.ids.lib.XFlush(window.ids.display)
    expected = "\n\n".join(CANVAS_HISTORY_TEXT)
    window.wait(lambda f: f["state"]["transcriptSelection"]["text"] == expected,
                "shift-click omitted text between virtualized endpoints")
    window.ids.key("c", "Control_L")
    window.click("draft")
    window.ids.key("v", "Control_L")
    window.state(draft=expected)
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")
    window.ids.key("w", "Control_L", "Alt_L")
    window.state(session=CANVAS_BOARD, tabs=1)


def journey(window, out, log):
    from shell_acceptance import set_appearance

    window.runner.contract["viewports"]["session-canvas"] = [1600, 1200]
    window.resize("session-canvas")
    set_appearance(window)
    blank = next(name for name in window.read()["anchors"] if name.startswith("tile-close-"))
    open_chat(window, CANVAS_BOT)
    window.click(blank)
    frame = window.wait(lambda f: f["state"]["tabs"] == 1 and any(
        name.startswith("bot-chat-identity/") for name in f["anchors"]), "Bot Chat header did not paint")
    bot_close = next(name for name in frame["anchors"] if name.startswith("tile-close-"))
    shot(window, out, "bot")
    window.click("layout-columns")
    window.state(layout="columns")
    open_chat(window, CANVAS_CHAT)
    frame, _ = wait_text(window, CANVAS_PROSE)
    bot_headers = [name for name in frame["anchors"] if name.startswith("bot-chat-header/")]
    require(len(bot_headers) == 1 and close_button(frame, bot_headers[0]) == bot_close,
            "the ordinary Bot Chat-titled conversation received bot chrome")
    check_pane_width(frame)
    shot(window, out, "split")
    drag_and_copy(window, out, next(n for n in frame["anchors"] if n.startswith("bot-chat-identity/")))

    window.click(bot_close)
    window.state(session=CANVAS_CHAT, tabs=1)
    frame, _ = wait_text(window, CANVAS_PROSE)
    require(not any(n.startswith("bot-chat-header/") for n in frame["anchors"]),
            "ordinary chat has Bot Chat chrome")
    check_pane_width(frame)
    shot(window, out, "normal")
    show_image(window, out, log)
    window.ids.key("w", "Control_L", "Alt_L")
    window.state(session=None, tabs=1)
    scroll_board(window, out)
    copy_virtualized_history(window)
    print("Session canvas acceptance passed at 1600x1200", flush=True)
