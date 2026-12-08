#!/usr/bin/env python3
"""Describe rendering differences in two saved PNGs using the parity decoder."""
import argparse
from collections import Counter
from dataclasses import dataclass
from hashlib import sha256
import json
from pathlib import Path
import struct
import subprocess

from parity import crop, magick, pixels, read_json, require


@dataclass(frozen=True)
class Region:
    name: str
    box: tuple[int, int, int, int]
    text: bool = False


def valid_box(box, width, height):
    return (isinstance(box, list) and len(box) == 4
            and all(type(value) is int for value in box)
            and 0 <= box[0] < box[2] <= width and 0 <= box[1] < box[3] <= height)


def layout_regions(layout, width, height):
    regions = []
    for name, entry in layout.get("regions", {}).items():
        require(name != "unassigned", "'unassigned' is reserved for uncovered pixels")
        require(valid_box(entry["box"], width, height), f"{name}: invalid region")
        text = entry.get("text", False)
        require(type(text) is bool, f"{name}: text must be a boolean")
        regions.append(Region(name, tuple(entry["box"]), text))
    return regions


def row_spans(regions, y, width):
    spans = sorted((left, right, region.name, region.text)
                   for region in regions
                   for left, top, right, bottom in [region.box]
                   if top <= y < bottom)
    end = 0
    for left, right, name, text in spans:
        require(end <= left, f"{name}: overlapping regions at row {y}")
        if end < left:
            yield end, left, "unassigned", False
        yield left, right, name, text
        end = right
    if end < width:
        yield end, width, "unassigned", False


def png_metadata(path, image):
    chunks = Counter()
    tags = {}
    with path.open("rb") as stream:
        ihdr = stream.read(26)
        stream.seek(8)
        while header := stream.read(8):
            length, name = struct.unpack(">I4s", header)
            name = name.decode("ascii")
            chunks[name] += 1
            if name in {"gAMA", "sRGB", "cHRM", "iCCP", "cICP"}:
                payload = stream.read(length)
                tags[name] = sha256(payload).hexdigest() if name == "iCCP" else payload.hex()
            else:
                stream.seek(length, 1)
            stream.seek(4, 1)  # Chunk CRC
            if name == "IEND":
                break
    without_srgb_option = magick(f"png:{path}", "-alpha", "on", "-depth", "8", "rgba:-")
    return {
        "png_mode": {2: "RGB8", 6: "RGBA8"}[ihdr[25]],
        "sha256": sha256(path.read_bytes()).hexdigest(),
        "chunks": dict(chunks),
        "color_chunks_hex_or_iccp_sha256": tags,
        "decoder_srgb_option_changes_bytes": image != without_srgb_option,
        "decoded_alpha": dict(Counter(image[3::4])),
    }


def is_flat(words, index, neighbors):
    center = words[index]
    return all(words[index + delta] == center for delta in neighbors)


def neighborhood_spread(words, index, neighbors):
    if is_flat(words, index, neighbors):
        return 0
    window = [words[index + delta] for delta in neighbors] + [words[index]]
    channels = [tuple((value >> shift) & 255 for value in window) for shift in (0, 8, 16, 24)]
    return max(max(channel) - min(channel) for channel in channels)


def classify(reference, candidate, width, height, regions):
    ref_words, cand_words = (memoryview(image).cast("I") for image in (reference, candidate))
    neighbors = (-width - 1, -width, -width + 1, -1, 1, width - 1, width, width + 1)
    counts = {"unassigned": Counter(), **{region.name: Counter() for region in regions}}
    classes = {
        "solid_3x3": Counter(), "low_variation_3x3": Counter(),
        "glyph_edge_or_ink": Counter(), "other_or_frame_edge": Counter(),
    }
    by_region = {name: Counter() for name in counts}
    sizes = Counter()
    for y in range(height):
        for left, right, name, text in row_spans(regions, y, width):
            sizes[name] += right - left
            changed = counts[name]
            for x in range(left, right):
                index = y * width + x
                if ref_words[index] == cand_words[index]:
                    continue
                start = index * 4
                pair = (reference[start:start + 4], candidate[start:start + 4])
                changed[pair] += 1
                inside = 0 < x < width - 1 and 0 < y < height - 1
                kind = "other_or_frame_edge"
                if inside:
                    ref_spread = neighborhood_spread(ref_words, index, neighbors)
                    cand_spread = neighborhood_spread(cand_words, index, neighbors)
                    spread = max(ref_spread, cand_spread)
                    if spread == 0:
                        kind = "solid_3x3"
                    elif spread <= 3:
                        kind = "low_variation_3x3"
                    elif text and spread >= 12:
                        kind = "glyph_edge_or_ink"
                classes[kind][pair] += 1
                by_region[name][kind] += 1
    return counts, classes, by_region, sizes


def summarize(pairs, size=None):
    changed = pairs.total()
    signed = [Counter() for _ in range(4)]
    max_delta = Counter()
    error = 0
    for (old, new), count in pairs.items():
        delta = [b - a for a, b in zip(old, new)]
        for histogram, value in zip(signed, delta):
            histogram[value] += count
        error += sum(map(abs, delta)) * count
        max_delta[max(map(abs, delta))] += count
    result = {
        "changed_pixels": changed,
        "sum_absolute_rgba_error": error,
        "signed_delta_by_channel": dict(zip("RGBA", signed)),
        "max_absolute_channel_delta": max_delta,
        "top_changed_rgba_pairs": [
            {"reference": list(old), "candidate": list(new), "pixels": count}
            for (old, new), count in pairs.most_common(5)
        ],
    }
    if size is not None:
        result["pixels"] = size
        for histogram in signed:
            histogram[0] += size - changed
        max_delta[0] += size - changed
    return result


def sample_points(points, images, width, height):
    def sample(image, x, y):
        index = y * width + x
        rgba = image[index * 4:index * 4 + 4]
        offsets = [dy * width + dx for dy in range(-2, 3) for dx in range(-2, 3)]
        window = [image[(index + delta) * 4:(index + delta + 1) * 4] for delta in offsets]
        channels = [sorted(channel) for channel in zip(*window)]
        return {
            "rgba": list(rgba),
            "median_5x5": [channel[12] for channel in channels],
            "range_5x5": [[channel[0], channel[-1]] for channel in channels],
        }

    output = {}
    for name, point in points.items():
        require(len(point) == 2 and all(type(value) is int for value in point),
                f"{name}: invalid sample coordinate")
        x, y = point
        require(2 <= x < width - 2 and 2 <= y < height - 2, f"{name}: sample needs a full 5×5 neighborhood")
        ref, cand = (sample(image, x, y) for image in images)
        output[name] = {"xy": point, "reference": ref, "candidate": cand,
                        "signed_delta": [b - a for a, b in zip(ref["rgba"], cand["rgba"])]}
    return output


def horizontal_repeat(probes, images, width, height):
    output = {}
    for name, probe in probes.items():
        box, lags = probe["box"], probe["lags"]
        require(valid_box(box, width, height), f"{name}: invalid repeat probe box")
        left, top, right, bottom = box
        require(lags and all(type(lag) is int and 0 < lag <= width - right for lag in lags),
                f"{name}: repeat probe runs outside image")
        patches = [crop(image, width, box) for image in images]
        pairs = Counter((patches[0][i:i + 4], patches[1][i:i + 4])
                        for i in range(0, len(patches[0]), 4)
                        if patches[0][i:i + 4] != patches[1][i:i + 4])
        output[name] = {
            "box": box,
            "pixel_pairs_per_lag": (right - left) * (bottom - top),
            "patch_sha256": [sha256(patch).hexdigest() for patch in patches],
            "cross_image_patch": summarize(pairs, (right - left) * (bottom - top)),
            "exact_within_image_matches": {
                lag: [sum(words[i] == words[i + lag]
                          for y in range(top, bottom) for i in range(y * width + left, y * width + right))
                      for words in (memoryview(image).cast("I") for image in images)]
                for lag in lags
            },
        }
    return output


def anchor_report(reference, candidate):
    output = {}
    for name in sorted(reference.keys() | candidate.keys()):
        old, new = reference.get(name, {}), candidate.get(name, {})
        pair = [old.get("rect"), new.get("rect")]
        output[name] = {
            "rects_64ths": pair,
            "rect_delta_64ths": [b - a for a, b in zip(*pair)] if all(pair) else None,
            "text": [{key: value for key, value in (anchor.get("text") or {}).items() if key != "value"}
                     for anchor in (old, new)],
            "text_value_matches": (old.get("text") or {}).get("value") == (new.get("text") or {}).get("value"),
            "ax_matches": old.get("ax") == new.get("ax"),
        }
    return output


def audit(ref_path, cand_path, layout):
    observations = [read_json(path.with_suffix(".json")) for path in (ref_path, cand_path)]
    viewport = observations[0]["viewport"]
    require(isinstance(viewport, list) and len(viewport) == 2
            and all(type(value) is int and value > 0 for value in viewport), "invalid viewport")
    require(viewport == observations[1]["viewport"], "viewport mismatch")
    width, height = viewport
    regions = layout_regions(layout, width, height)
    images = [pixels(path, width, height) for path in (ref_path, cand_path)]
    counts, classes, by_region, sizes = classify(*images, width, height, regions)
    totals = Counter()
    for pairs in counts.values():
        totals.update(pairs)
    return {
        "viewport": viewport,
        "inputs": [png_metadata(path, image) for path, image in zip((ref_path, cand_path), images)],
        "checks": [obs["checks"] for obs in observations],
        "anchors": anchor_report(*(obs["anchors"] for obs in observations)),
        "full_frame": summarize(totals, width * height),
        "regions": {
            name: {"changed_pixel_classes": dict(by_region[name]), **summarize(pairs, sizes[name])}
            for name, pairs in counts.items()
        },
        "layout_regions": {region.name: {"box": region.box, "text": region.text} for region in regions},
        "changed_pixel_classes": {name: summarize(pairs) for name, pairs in classes.items()},
        "samples": sample_points(layout.get("samples", {}), images, width, height),
        "horizontal_repeat": horizontal_repeat(layout.get("horizontal_repeat", {}), images, width, height),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="reference PNG with adjacent JSON")
    parser.add_argument("candidate", type=Path, help="candidate PNG with adjacent JSON")
    parser.add_argument("--layout", type=Path, help="JSON with named regions and samples")
    parser.add_argument("--scene", help="select a key in a multi-scene layout")
    args = parser.parse_args()
    try:
        layout = read_json(args.layout) if args.layout else {}
        if args.scene:
            layout = layout[args.scene]
        print(json.dumps(audit(args.reference, args.candidate, layout), sort_keys=True, indent=2))
    except (OSError, ValueError, KeyError, TypeError, struct.error, subprocess.SubprocessError) as error:
        parser.exit(2, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
