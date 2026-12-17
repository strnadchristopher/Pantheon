"""Consecutive wrapped paragraphs dense with inline code must not paint over each other."""
from itertools import pairwise

from parity_driver import apply_rect, require

SID = "transcript-paragraphs"


def paragraph_overlaps(anchors):
    """Text painted outside its laid-out box, or boxes stacked onto each other."""
    problems = []
    rows = {}
    for key, anchor in anchors.items():
        text = anchor.get("text")
        if not key.startswith("transcript-text/") or not isinstance(text, dict):
            continue
        box = apply_rect(anchor)
        painted = max(rect[3] / 64 for rect in text["lineRects"])
        if painted > box[3] + 1:
            problems.append(f"{key} paints to {painted:.1f} below its box bottom {box[3]:.1f}")
        rows.setdefault(key.split("/")[1].split("-")[0], []).append((box, key))
    for boxes in rows.values():
        for (above, a), (below, b) in pairwise(sorted(boxes, key=lambda item: item[0][1])):
            if above[3] > below[1] + 1:
                problems.append(f"{a} {above} overlaps {b} {below}")
    return problems


def paragraphs_journey(window, out):
    from transcript_details_acceptance import select
    sizes = [("wide", window.runner.contract["viewports"]["wide"]),
             ("narrow", window.runner.contract["viewports"]["narrow"]),
             ("tight", [760, 720])]
    for name, (width, height) in sizes:
        window.ids.resize(window.window, width, height)
        window.viewport = [width, height]
        window.wait(lambda f: f["viewport"] == [width, height], f"viewport did not reach {name}")
        select(window, SID)
        frame = window.wait(lambda f: sum(k.startswith("transcript-text/") for k in f["anchors"]) >= 6,
                            "paragraph fixture did not paint")
        window.png(out / f"transcript-paragraphs-{name}.png")
        problems = paragraph_overlaps(frame["anchors"])
        require(not problems, f"paragraphs overlap at {name} {width}x{height}: " + "; ".join(problems[:4]))
    window.resize("wide")
