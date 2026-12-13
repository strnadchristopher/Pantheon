"""Frame-time benchmark for the MVP transcript (run via `archie.sh perf`).

The fixture runs with PARITY_LONG=1 (a 400-message markdown session plus a
~6,000-char streamed reply) and the app with PANTHEON_FRAME_LOG=1, so its
stderr (runner.log) carries `frame_stats` lines. This journey opens the long
session, scrolls it hard, then streams a reply and lets the reveal finish.
It exposes the same names the Gamescope runner imports from shell_acceptance.
"""
import json
import os
import time
from pathlib import Path

from parity_driver import X11, Window, apply_rect, require

VIEWPORTS = {"wide": [1280, 860], "narrow": [1024, 720]}
SESSION_ROWS = 3
SEED = "stored:fixture-seed"


def wheel(window, position, clicks, button, pause):
    window.ids.move_in_client(window.window, *position)
    for _ in range(clicks):
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(pause)


def journey(window, out, _log):
    frame = window.wait(lambda f: f["state"]["boot"] in ("ready", "welcome"), "fixture not ready")
    if frame["state"]["boot"] == "welcome":
        window.ids.key("Escape")
    window.ready()
    window.resize("wide")
    window.click(SEED)
    frame = window.wait(lambda f: len(f["state"]["messages"]) >= 400, "long session did not load")
    print(f"perf: long session open with {len(frame['state']['messages'])} messages", flush=True)
    time.sleep(1.0)
    window.png(out / "perf-long-bottom.png")

    content = json.loads(Path(os.environ["PARITY_CONTENT"]).read_text(encoding="utf-8"))
    # Any prompt that isn't a scripted fixture command gets the ~6,000-char reply at 40 deltas/s.
    window.runner.content = {**content, "prompt": "benchmark the long stream"}
    window.submit()
    window.wait(lambda f: f["state"]["running"] or len(f["state"]["messages"]) > 401, "stream did not start")
    t0 = time.monotonic()
    time.sleep(1.2)
    window.png(out / "perf-midstream.png")
    window.wait(lambda f: not f["state"]["running"], "stream did not finish")
    print(f"perf: stream finished in {time.monotonic() - t0:.2f}s", flush=True)
    time.sleep(3.0)  # let the reveal drain at its own pace
    window.png(out / "perf-streamed.png")

    w, h = window.viewport
    # The session opens as a tile beside the empty New chat tile; aim at the right (transcript) pane.
    middle = (round(w * 0.86), round(h * 0.45))
    t0 = time.monotonic()
    wheel(window, middle, 240, 4, 0.008)   # fling up
    time.sleep(0.3)
    window.png(out / "perf-long-mid.png")
    wheel(window, middle, 240, 5, 0.008)   # and back down
    print(f"perf: 480 wheel steps in {time.monotonic() - t0:.2f}s", flush=True)
    time.sleep(0.5)
    (out / "perf-final.json").write_text(json.dumps(window.read()), encoding="utf-8")
    # A blocked command produces no new data. Measure only the native client,
    # excluding the Python fixture, compositor and GPU driver processes.
    window.runner.content = {**content, "prompt": "fixture activity"}
    window.submit()
    window.state(running=True)
    window.png(out / "perf-waiting.png")
    time.sleep(1.)
    stat = Path(f"/proc/{window.proc.pid}/stat")

    def ticks():
        fields = stat.read_text(encoding="utf-8").rsplit(") ", 1)[1].split()
        return int(fields[11]) + int(fields[12])

    start, before = time.monotonic(), ticks()
    time.sleep(4.)
    cpu = (ticks() - before) / os.sysconf("SC_CLK_TCK") / (time.monotonic() - start)
    require(window.read()["state"]["running"], "tool finished before CPU sample")
    print(f"perf: waiting tool CPU {100 * cpu:.1f}% of one core", flush=True)
    print("perf: done", flush=True)
