#!/usr/bin/env python3
"""Exercise native workspace motion over X11 and report GPUI paint intervals."""
import itertools
import argparse
import json
import os
from pathlib import Path
import statistics
import tempfile
from types import SimpleNamespace

from parity_driver import Unavailable, Window, X11, require


FIXTURES = Path(__file__).resolve().parents[1] / "tests/fixtures/parity"


def extent(rect):
    return (rect[2] - rect[0], rect[3] - rect[1]) if rect else (0, 0)


def check_transition(window, trace, action, surface, anchor, finished, reduced, max_gap):
    def samples():
        return [json.loads(line) for line in trace.read_text().splitlines() if line.endswith("}")]

    previous = samples()
    start = extent(previous[-1]["rects"].get(anchor))
    action()
    window.wait(
        lambda f: not f["state"]["motion"][surface] and finished(f),
        f"{surface} did not reach the requested settled state",
    )
    frames = samples()[len(previous):]
    end = extent(frames[-1]["rects"].get(anchor))
    # An unmounted dock has no height either, but only its width travels.
    axis = max(range(2), key=lambda i: abs(end[i] - start[i])) if surface == "panes" else 0
    lo, hi = sorted((start[axis], end[axis]))
    require(lo < hi, f"{surface} did not change {anchor} geometry")
    moving = [frame for frame in frames if frame["moving"][surface]]
    if reduced:
        require(not moving, f"{surface} requested motion with reduced motion enabled")
        require(not any(lo < extent(f["rects"].get(anchor))[axis] < hi for f in frames),
                f"{surface} painted an intermediate rectangle with reduced motion enabled")
        print(f"{surface} {start} → {end} (1/64 px), immediate")
        return

    intermediate = {
        extent(f["rects"].get(anchor))[axis] for f in moving
        if lo < extent(f["rects"].get(anchor))[axis] < hi
    }
    require(len(intermediate) >= 2, f"{surface} painted fewer than two distinct intermediate sizes")
    first = frames.index(moving[0])
    last = frames.index(moving[-1])
    burst = frames[first:last + 2]  # Include the paint that settles the transition.
    gaps = [b["ms"] - a["ms"] for a, b in itertools.pairwise(burst)]
    print(f"{surface} {start} → {end} (1/64 px), {len(burst)} paints, "
          f"median {statistics.median(gaps):.1f} ms, max {max(gaps):.1f} ms")
    if max_gap is not None:
        require(max(gaps) <= max_gap, f"{surface} exceeded {max_gap:g} ms between paints")


def exercise(window, trace, reduced, max_gap):
    window.resize("tiling")
    window.ready()
    window.submit()
    window.settled()
    frame = window.state(tabs=1)
    survivor, = (key for key in frame["anchors"] if key.startswith("session-pane/"))

    def check(action, surface, anchor, finished):
        check_transition(window, trace, action, surface, anchor, finished, reduced, max_gap)

    check(lambda: window.ids.key("Return", "Control_L", "Alt_L"),
          "panes", survivor, lambda f: f["state"]["tabs"] == 2)
    split = window.state(tabs=2)
    added, = (key for key in split["anchors"]
              if key.startswith("session-pane/") and key != survivor)
    close = f"tile-close-{added.rsplit('/', 1)[1]}"
    check(lambda: window.click(close), "panes", survivor, lambda f: f["state"]["tabs"] == 1)
    require(added not in window.read()["anchors"], "closed session still has a painted pane")

    for opener, expected in (("rightbar-toggle", True), ("rightbar-close", False)):
        check(lambda: window.click(opener), "rightbar", "rightbar-panel",
              lambda f: ("rightbar-panel" in f["anchors"]) == expected)

    window.ids.key("k", "Control_L")
    window.state(overlay="palette")
    window.ids.type_ascii("Probe: open workspace")
    check(lambda: window.ids.key("Return"), "plugin", "plugin-workspace",
          lambda f: "plugin-workspace" in f["anchors"])
    check(lambda: window.click("native-pane-close"), "plugin", "plugin-workspace",
          lambda f: "plugin-workspace" not in f["anchors"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--max-gap-ms", type=float, help="optional paint interval budget")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    contract = json.loads((FIXTURES / "scenes.json").read_text())
    content_path = FIXTURES / "content.json"
    content = json.loads(content_path.read_text())
    os.environ["PARITY_CONTENT"] = str(content_path)
    os.environ.pop("WAYLAND_DISPLAY", None)
    x11 = X11()
    try:
        with tempfile.TemporaryDirectory(prefix="pantheon-motion-") as work:
            for reduced in (False, True):
                print("Reduced motion" if reduced else "Display-paced motion", flush=True)
                private = Path(work) / ("reduced" if reduced else "animated")
                private.mkdir()
                for variable in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                                 "XDG_STATE_HOME", "HERMES_HOME"):
                    path = private / variable.lower()
                    path.mkdir()
                    os.environ[variable] = str(path)
                os.environ.update(PANTHEON_REDUCE_MOTION=str(int(reduced)),  # health: allow HX002 -- clears the existing alias shell_widgets.rs reads, so an inherited value cannot skew the run
                                  PANTHEON_REDUCED_MOTION="0", HERMES_GPUI_REDUCED_MOTION="0")
                trace = private / "observed.motion.jsonl"
                trace.touch()
                runner = SimpleNamespace(binary=binary, private=private, contract=contract,
                                         content=content, x11=x11, extra=[])
                with Window(runner, private=private, native_plugins=True) as window:
                    exercise(window, trace, reduced, args.max_gap_ms)
    finally:
        x11.close()


if __name__ == "__main__":
    try:
        main()
    except Unavailable as error:
        raise SystemExit(str(error)) from None
