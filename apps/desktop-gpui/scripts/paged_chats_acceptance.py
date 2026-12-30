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
    """Text up, resume held: send two messages, then let the resume answer (or refuse once)."""
    reset_journey_chat(window)
    reveal_row(window, f"stored:{sid}")
    hold = log.with_name("paged-resume.hold")
    refuse = log.with_name("paged-resume.fail")
    hold.touch()
    sent = [f"Early message for {sid}", f"Second message for {sid}"]

    def submits():
        return [c for c in lines(log, "composer-calls.jsonl") if c["method"] == "prompt.submit" and c["session_id"] == sid]

    try:
        window.click(f"stored:{sid}")
        window.wait(lambda f: tab(f, sid).get("refreshing") and tab(f, sid)["messages"], "no text before the resume")
        window.click("draft")
        for text in sent:
            window.ids.type_ascii(text)
            window.state(draft=text)
            window.ids.key("Return")
            window.wait(lambda f: not f["state"]["draft"], "Enter did nothing")
        time.sleep(0.4)
        require(tab(window.read(), sid)["refreshing"], "the resume was not held")
        require(not submits(), "a message went before the chat connected")
        window.png(out / f"paged-{sid}-waiting.png")
        if refused:
            refuse.touch()
    finally:
        hold.unlink()
    if refused:  # not a failure that passes by itself, so it waits for the person
        window.wait(lambda f: "outbox-retry" in f["anchors"], "a refused chat offered no Retry")
        require(not submits(), "a message went to a chat that refused to open")
        window.png(out / f"paged-{sid}-refused.png")
        window.click("outbox-retry")
    window.wait(lambda f: len(submits()) >= 2 and not tab(f, sid)["refreshing"], "a message was lost")
    require(not refuse.exists(), "the chat was never refused")
    time.sleep(1.5)  # long enough for a repeat to show
    calls, frame = submits(), window.read()
    require(len(calls) == 2 and len({c["input_id"] for c in calls}) == 2, f"two messages went as {calls}")
    if sid == "connect-running":  # the synthetic gateway takes queued messages but never runs them
        require(all(c["queued"] for c in calls), f"a message cut a running reply short: {calls}")
    else:
        shown = [text for role, text in frame["state"]["messages"] if role == "user" and text in sent]
        require(shown == sent, f"the chat shows {shown}")
    window.png(out / f"paged-{sid}-sent.png")


def journey(window, out, log):
    window.resize("wide")
    send_while_connecting(window, out, log, "connect-idle")
    send_while_connecting(window, out, log, "connect-running")
    send_while_connecting(window, out, log, "connect-refused", refused=True)
    scroll_back(window, out, log)
    reset_journey_chat(window)
    print("Paged chats journey passed", flush=True)
