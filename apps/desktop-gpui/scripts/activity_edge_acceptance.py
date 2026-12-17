"""The composer's activity edge: a slim rainbow over the input's top border
that flows left to right in a seamless loop while a turn runs, and is gone
once it ends. It never shows an estimate."""
import colorsys
import itertools
import json
import time

from parity_driver import apply_rect, require


def _edge(window):
    anchors = window.read()["anchors"]
    require("turn-progress" in anchors and "turn-progress-flow" in anchors,
            "the running turn has no activity edge")
    require("turn-progress-estimate" not in anchors, "the activity edge still draws an estimate")
    return apply_rect(anchors["turn-progress"]), apply_rect(anchors["turn-progress-flow"])


def _hues(path, track, viewport):
    """Distinct hue bins along the edge's line, and the line's pixels."""
    from PIL import Image

    image = Image.open(path).convert("RGB")
    scale = image.width / viewport[0]
    left, top, right, bottom = track
    y = round((top + bottom) / 2 * scale)
    row = [image.getpixel((x, y)) for x in range(round(left * scale) + 2, round(right * scale) - 2)]
    bins = set()
    for r, g, b in row:
        h, s, v = colorsys.rgb_to_hsv(r / 255, g / 255, b / 255)
        if s > 0.3 and v > 0.3:
            bins.add(int(h * 12) % 12)
    return bins, row


def check_flow(window, out, name="activity-edge"):
    """While the turn runs: the edge sits on the border, its strip is two
    copies of one rainbow turn sliding right, and the painted line changes."""
    track, flow = _edge(window)
    width = track[2] - track[0]
    require(abs((flow[2] - flow[0]) - 2 * width) <= 2, "the flowing strip is not two tiled copies")
    require(abs((flow[1] + flow[3]) / 2 - (track[1] + track[3]) / 2) <= 1,
            "the rainbow line is off the composer's top border")
    lefts = []
    for _ in range(8):
        lefts.append(_edge(window)[1][0] - track[0])
        time.sleep(0.09)
    require(all(-width - 1 <= left <= 1 for left in lefts), f"strip left the edge: {lefts}")
    # The strip moves right (by less than a copy per sample), wrapping by one copy.
    steps = [(b - a) % width for a, b in itertools.pairwise(lefts)]
    require(len(set(round(left) for left in lefts)) >= 4, f"the edge is not flowing: {lefts}")
    require(all(0 < step < width / 2 for step in steps), f"the edge does not flow left to right: {steps}")
    viewport = window.read()["viewport"]
    shots = []
    for ix in range(3):
        path = out / f"{name}-{ix}.png"
        window.png(path)
        shots.append(path)
        time.sleep(0.35)
    rows = []
    for path in shots:
        bins, row = _hues(path, track, viewport)
        require(len(bins) >= 6, f"{path.name}: the edge is not a rainbow ({sorted(bins)})")
        # No dark seams where the rainbow's slices meet.
        values = sorted(max(pixel) for pixel in row)
        median = values[len(values) // 2]
        seams = [x for x, pixel in enumerate(row) if max(pixel) < median * 0.8]
        require(not seams, f"{path.name}: dark seams along the edge at {seams[:8]}")
        rows.append(row)
    require(rows[0] != rows[1] or rows[1] != rows[2], "the painted edge did not move between frames")
    (out / f"{name}.json").write_text(json.dumps({
        "track": track, "strip": flow, "lefts": lefts, "steps": steps,
        "hue_bins": [sorted(_hues(path, track, viewport)[0]) for path in shots],
    }, indent=2), encoding="utf-8")
    print(f"Activity edge flows left to right: lefts {[round(v) for v in lefts]}", flush=True)


def check_idle(window, out, name="activity-edge-idle"):
    """Once the turn has ended the edge is gone and nothing on it animates."""
    anchors = window.read()["anchors"]
    require("turn-progress" not in anchors and "turn-progress-flow" not in anchors,
            "the activity edge outlived the turn")
    window.png(out / f"{name}.png")
    print("Activity edge gone once idle", flush=True)


def sustained_flow(window, out):
    """Hold a quiet running turn for 65 seconds, then stop it."""
    window.click("draft")
    window.ids.type_ascii("fixture activity")
    window.state(draft="fixture activity")
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["running"] and "turn-progress-flow" in f["anchors"]
                and any(key.startswith("tool-line/") for key in f["anchors"]),
                "the fixture turn did not reach the held tool call")
    window.ids.move(0, 0)
    check_flow(window, out, "activity-edge-start")

    start = last_change = time.monotonic()
    previous_left = None
    with (out / "activity-edge-motion.jsonl").open("w", encoding="utf-8") as trace:
        while True:
            track, strip = _edge(window)
            now = time.monotonic()
            left = strip[0] - track[0]
            trace.write(json.dumps({"seconds": now - start, "left": left}) + "\n")
            if left != previous_left:
                previous_left, last_change = left, now
            require(now - last_change < 0.75, f"activity edge stalled at {now - start:.2f}s")
            if now - start >= 65:
                break
            time.sleep(0.09)

    check_flow(window, out, "activity-edge-after-65s")
    window.click("stop")
    window.wait(lambda f: not f["state"]["running"] and "turn-progress" not in f["anchors"],
                "the activity edge outlived the stopped turn")
    check_idle(window, out)
