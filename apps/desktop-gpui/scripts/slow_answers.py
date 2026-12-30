"""The journeys' side of the slow gateway (`slow_answers_fixture.py`)."""
import json
import time

from parity_driver import require


def sent(log):
    path = log.with_name("answers-sent.json")
    try:
        return len(json.loads(path.read_text(encoding="utf-8")))
    except (OSError, ValueError):
        return 0


def hold(log):
    log.with_name("answers-hold").touch()


def release(log, lost=False):
    if lost:
        log.with_name("answers-lost").touch()
    log.with_name("answers-hold").unlink()


def double_click(window, name):
    window.click(name)
    for down in (True, False):
        window.ids.button(down, 1)


def stays(window, condition, reason, seconds=1.5):
    """`condition` holds in every frame read for `seconds`."""
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        frame = window.read()
        require(frame is None or condition(frame), reason)
        time.sleep(0.03)
