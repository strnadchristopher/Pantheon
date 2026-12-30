"""Long chats read a page at a time (`PARITY_PAGED_CHATS_ONLY=1`), synthetic only.

Scrolling back through 700 rows keeps every row on screen in place as older pages land, and a
message sent while the chat's text is up but its resume has not answered goes exactly once.
"""
import json
import time

from parity_driver import apply_rect, require
from scrollbar_acceptance import CHAT, bar, fraction, move, open_chat
from shell_acceptance import reset_journey_chat, reveal_row
from transcript_fixture import LONG_CHAT, PAGED_CHAT_ROWS


def lines(log, name):
    path = log.with_name(name)
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def older(log, sid):
    return [r["cursor"] for r in lines(log, "paged-requests.jsonl") if r["sid"] == sid and r["cursor"]]


def rows_on_screen(frame):
    return {int(k.split("/")[1]): apply_rect(a) for k, a in frame["anchors"].items() if k.startswith("transcript-message/")}


def wheel_up(window, count=1):
    for _ in range(count):
        window.ids.button(True, 4)
        window.ids.button(False, 4)
        time.sleep(0.02)


def settled(window):
    """The rows on screen once two reads 120 ms apart agree."""
    was = None
    for _ in range(40):
        now = rows_on_screen(window.read())
        if now and now == was:
            return now
        was = now
        time.sleep(0.12)
    raise AssertionError("the chat never came to rest")


def scroll_back(window, out, log):
    open_chat(window, LONG_CHAT)
    first = bar(window, CHAT)
    require(first["rows"] < PAGED_CHAT_ROWS, f"the whole chat was loaded at once: {first}")
    require(fraction(first) > 0.99, f"did not open at the tail: {first}")
    time.sleep(1)
    require(not older(log, LONG_CHAT), "read older pages before any scroll")
    left, top, right, bottom = first["view"]
    move(window, (left + right) / 2, (top + bottom) / 2)
    shifts = []
    while (rows := bar(window, CHAT)["rows"]) < PAGED_CHAT_ROWS:
        seen = len(older(log, LONG_CHAT))
        for _ in range(400):
            wheel_up(window)
            if len(older(log, LONG_CHAT)) > seen:
                break
        require(len(older(log, LONG_CHAT)) > seen, "scrolling up asked for nothing")
        wheel_up(window, 25)  # on to the very first loaded row
        before = settled(window)
        require(bar(window, CHAT)["rows"] == rows, "the page landed before the journey looked")
        added = bar(window, CHAT, lambda b: b["rows"] > rows, "did not take the older page")["rows"] - rows
        after = settled(window)
        same = [(at, after[ix + added]) for ix, at in before.items() if ix + added in after]
        require(same, f"nothing on screen survived the page: {sorted(before)} {sorted(after)} +{added}")
        shifts.append(round(max(abs(a[1] - b[1]) for a, b in same), 2))
    window.png(out / "paged-scrolled-back.png")
    print("Older pages moved the rows on screen by", shifts, "px", flush=True)
    require(shifts and max(shifts) <= 1, f"an older page moved the rows on screen: {shifts}")
    cursors = older(log, LONG_CHAT)
    require(len(set(cursors)) == len(cursors), f"a page was read twice: {cursors}")

    open_chat(window, "scroll-home")
    require(bar(window, CHAT)["rows"] < PAGED_CHAT_ROWS, "the second chat was loaded at once")
    window.click("transcript-viewport")
    window.ids.key("Home")
    bar(window, CHAT, lambda b: b["rows"] == PAGED_CHAT_ROWS and b["offset"] < 1, "Home did not reach the first message")


def tab(frame, sid):
    return next((t for t in frame["state"]["navigationTabs"] if t["session"] == sid), {})


def send_while_connecting(window, out, log, sid, refused=False):
    """Text up, resume held: send, try a second one, then let the resume answer."""
    reset_journey_chat(window)
    reveal_row(window, f"stored:{sid}")
    hold = log.with_name("paged-resume.hold")
    hold.touch()
    sent = f"Early message for {sid}"
    try:
        window.click(f"stored:{sid}")
        window.wait(lambda f: tab(f, sid).get("refreshing") and tab(f, sid)["messages"], "no text before the resume")
        window.click("draft")
        window.ids.type_ascii(sent)
        window.state(draft=sent)
        window.ids.key("Return")
        window.wait(lambda f: "composer-send-pending" in f["anchors"] and not f["state"]["draft"], "Enter did nothing")
        window.ids.type_ascii("Second")
        window.state(draft="Second")
        window.ids.key("Return")
        time.sleep(0.4)
        frame = window.read()
        require(frame["state"]["draft"] == "Second", "a second Enter lost or replaced a message")
        require(tab(frame, sid)["refreshing"], "the resume was not held")
        window.png(out / f"paged-{sid}-waiting.png")
        if refused:
            log.with_name("paged-resume.fail").touch()
    finally:
        hold.unlink()
    if refused:
        window.wait(lambda f: "composer-send-failed" in f["anchors"], "a refused chat hid the unsent message")
        window.png(out / f"paged-{sid}-refused.png")
        window.click("composer-send-retry")

    def submits():
        return [c for c in lines(log, "composer-calls.jsonl") if c["method"] == "prompt.submit" and c["session_id"] == sid]

    window.wait(lambda f: submits() and not tab(f, sid)["refreshing"], "the message was lost")
    time.sleep(1.5)  # long enough for a repeat to show
    calls, frame = submits(), window.read()
    require(len(calls) == 1, f"the message was sent {len(calls)} times: {calls}")
    require(bool(calls[0]["queued"]) == (sid == "connect-running"), f"wrong kind of send: {calls}")
    require(frame["state"]["draft"] == "Second", "the second message left the composer")
    shown = [text for role, text in frame["state"]["messages"] if role == "user" and text == sent]
    require(len(shown) == 1, f"the message shows {len(shown)} times")
    window.png(out / f"paged-{sid}-sent.png")
    window.click("draft")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")


def journey(window, out, log):
    window.resize("wide")
    send_while_connecting(window, out, log, "connect-idle")
    send_while_connecting(window, out, log, "connect-running")
    send_while_connecting(window, out, log, "connect-refused", refused=True)
    scroll_back(window, out, log)
    reset_journey_chat(window)
    print("Paged chats journey passed", flush=True)
