#!/usr/bin/env python3
"""Validate and compare frame bundles from independent Desktop producers."""
import argparse
import json
import math
import re
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CONTRACT = json.loads((ROOT / "fixtures/scenes.json").read_text(encoding="utf-8-sig"))
ENV_FIELDS = {"os", "arch", "display", "locale", "timezone", "scale", "motion", "fontsSha256"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_json(path):
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), f"{path.name}: duplicate JSON key")
        return result

    return json.loads(path.read_text(encoding="utf-8-sig"), object_pairs_hook=unique)


def magick(*args, data=None):
    return subprocess.run(
        ["magick", "-limit", "memory", "128MiB", "-limit", "disk", "0", *args],
        input=data, capture_output=True, check=True, timeout=30,
    ).stdout


def pixels(path, width, height):
    with path.open("rb") as source:
        header = source.read(26)
    require(
        len(header) == 26 and header[:16] == b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
        f"{path.name}: expected PNG",
    )
    require(struct.unpack(">II", header[16:24]) == (width, height), f"{path.name}: PNG dimensions differ")
    require(header[24] == 8 and header[25] in (2, 6), f"{path.name}: expected 8-bit RGB or RGBA PNG")
    rgba = magick(f"png:{path}", "-colorspace", "sRGB", "-alpha", "on", "-depth", "8", "rgba:-")
    require(len(rgba) == width * height * 4, f"{path.name}: incomplete or multiframe PNG")
    require(rgba != rgba[:4] * (width * height) and any(rgba[3::4]), f"{path.name}: flat or invisible frame")
    return rgba


def box(rect, width, height, label):
    require(
        isinstance(rect, list) and len(rect) == 4
        and all(type(n) is int for n in rect),
        f"{label}: expected integer coordinates in 1/64 logical pixels",
    )
    left, top, right, bottom = rect
    require(0 <= left < right <= width * 64 and 0 <= top < bottom <= height * 64,
            f"{label}: empty or out-of-bounds rectangle {rect}")
    return left // 64, top // 64, math.ceil(right / 64), math.ceil(bottom / 64)


def validate_anchor(anchor, width, height, label):
    require(isinstance(anchor, dict) and set(anchor) == {"rect", "ax", "text"}, f"{label}: anchor fields")
    bounds = box(anchor["rect"], width, height, label)
    ax = anchor["ax"]
    require(
        ax is None or (
            isinstance(ax, dict) and set(ax) == {"role", "name", "focused", "disabled"}
            and isinstance(ax["role"], str) and ax["role"] and isinstance(ax["name"], str)
            and type(ax["focused"]) is bool and type(ax["disabled"]) is bool
        ),
        f"{label}: accessibility observation",
    )
    if anchor["text"] is not None:
        value = anchor["text"]
        require(
            isinstance(value, dict) and set(value) == {"value", "fonts", "size", "lineRects"}
            and isinstance(value["value"], str) and value["value"].strip()
            and isinstance(value["fonts"], list) and value["fonts"]
            and all(isinstance(font, str) and font for font in value["fonts"])
            and value["fonts"] == sorted(set(value["fonts"]))
            and type(value["size"]) is int and value["size"] > 0
            and isinstance(value["lineRects"], list) and value["lineRects"],
            f"{label}: expected rendered text, actual font families and line rectangles",
        )
        for line in value["lineRects"]:
            box(line, width, height, label)
    return bounds


def validate_environment(env):
    require(isinstance(env, dict) and set(env) == ENV_FIELDS, "environment fields differ")
    for key, value in {
        "os": "linux", "display": "x11", "locale": "en-US", "timezone": "UTC",
        "scale": 1, "motion": "reduce",
    }.items():
        require(type(env[key]) is type(value) and env[key] == value, f"environment {key}: expected {value}")
    require(env["arch"] in ("x64", "arm64"), "unsupported architecture")
    require(isinstance(env["fontsSha256"], str) and re.fullmatch("[0-9a-f]{64}", env["fontsSha256"]),
            "expected system font fingerprint")


def validate_bundle(root, expected_producer=None, contract=CONTRACT, *, scene=None):
    manifest = read_json(root / "run.json")
    fields = {"schema", "base", "producer", "environment"}
    if scene is None:
        require("scene" not in manifest, "focused capture cannot satisfy the full parity gate")
        scenes = contract["scenes"]
    else:
        require(scene in contract["scenes"], f"unknown scene: {scene}")
        require(manifest.get("scene") == scene, f"expected focused capture of {scene}")
        fields.add("scene")
        scenes = {scene: contract["scenes"][scene]}
    require(set(manifest) == fields, "run manifest fields differ")
    require(type(manifest["schema"]) is int and manifest["schema"] == contract["schema"]
            and manifest["base"] == contract["base"], "run base or schema differs")
    require(manifest["producer"] in ("electron", "native"), "unknown producer")
    if expected_producer:
        require(manifest["producer"] == expected_producer, f"expected {expected_producer} producer")
    if scene is not None:
        require(manifest["producer"] == "electron", "focused capture requires Electron")
    validate_environment(manifest["environment"])
    expected = {"run.json"} | {f"{name}.{ext}" for name in scenes for ext in ("json", "png")}
    actual = {entry.name for entry in root.iterdir()}
    require(actual == expected, f"bundle files differ: missing {sorted(expected - actual)}, extra {sorted(actual - expected)}")
    require(all(entry.is_file() and not entry.is_symlink() for entry in root.iterdir()), "expected regular bundle files")
    frames = {}
    for name, (size, anchor_names, checks) in scenes.items():
        width, height = contract["viewports"][size]
        frame = read_json(root / f"{name}.json")
        require(set(frame) == {"viewport", "anchors", "checks"}, f"{name}: frame fields differ")
        require(frame["viewport"] == [width, height]
                and all(type(n) is int for n in frame["viewport"]), f"{name}: viewport differs")
        require(set(frame["checks"]) == set(checks) and all(v is True for v in frame["checks"].values()),
                f"{name}: missing or unsuccessful interaction check")
        require(set(frame["anchors"]) == set(anchor_names), f"{name}: missing or extra anchor")
        for key, anchor in frame["anchors"].items():
            validate_anchor(anchor, width, height, f"{name}/{key}")
        for key in ("reply", "draft", "code"):
            if key in anchor_names:
                require(frame["anchors"][key]["text"] is not None, f"{name}/{key}: text observation required")
        for key in ("stop", "close", "blockAction", "paletteInput", "updateAction", "retry", "modelPicker", "send"):
            if key in anchor_names:
                require(frame["anchors"][key]["ax"] is not None, f"{name}/{key}: AX observation required")
        frames[name] = (frame, pixels(root / f"{name}.png", width, height))
    if scene is None:
        for first, second in contract["distinct"]:
            require(frames[first][1] != frames[second][1], f"{first}/{second}: identical images across distinct scenes")
    return manifest, frames


def crop(image, width, bounds):
    x0, y0, x1, y1 = bounds
    return b"".join(image[(y * width + x0) * 4:(y * width + x1) * 4] for y in range(y0, y1))


def write_png(path, image, width, height):
    magick("-size", f"{width}x{height}", "-depth", "8", "rgba:-", f"PNG32:{path}", data=image)


def difference(reference, candidate):
    diff = bytearray(reference)
    changed = 0
    for offset in range(0, len(reference), 4):
        if reference[offset:offset + 4] != candidate[offset:offset + 4]:
            diff[offset:offset + 4] = b"\xff\x00\xff\xff"
            changed += 1
    return changed, diff


def compare(reference, candidate, report, contract=CONTRACT, second_producer="native", *, scene=None):
    ref_manifest, refs = validate_bundle(reference, "electron", contract, scene=scene)
    native_manifest, natives = validate_bundle(candidate, second_producer, contract, scene=scene)
    require(ref_manifest["environment"] == native_manifest["environment"], "capture environments differ")
    report.mkdir()
    findings = {}
    for name, (ref_frame, ref_rgba) in refs.items():
        native_frame, native_rgba = natives[name]
        if ref_frame == native_frame and ref_rgba == native_rgba:
            continue
        width, height = ref_frame["viewport"]
        changed, diff = difference(ref_rgba, native_rgba) if ref_rgba != native_rgba else (0, ref_rgba)
        changes = {}
        for key, anchor in ref_frame["anchors"].items():
            observed = native_frame["anchors"][key]
            bounds = box(anchor["rect"], width, height, key)
            # Always crop both inputs at the reference coordinates so a shift cannot align itself away.
            ref_crop = crop(ref_rgba, width, bounds)
            native_crop = crop(native_rgba, width, bounds)
            if anchor != observed or ref_crop != native_crop:
                crop_width, crop_height = bounds[2] - bounds[0], bounds[3] - bounds[1]
                crop_diff, crop_image = difference(ref_crop, native_crop) if ref_crop != native_crop else (0, ref_crop)
                for source, data in (("electron", ref_crop), ("candidate", native_crop), ("diff", crop_image)):
                    write_png(report / f"{name}.{key}.{source}.png", data, crop_width, crop_height)
                changes[key] = {"changedPixels": crop_diff, "electron": anchor, "candidate": observed}
        if changed:
            write_png(report / f"{name}.diff.png", diff, width, height)
        findings[name] = {"changedPixels": changed, "anchors": changes}
    (report / "comparison.json").write_text(json.dumps(findings, indent=2) + "\n", encoding="utf-8")
    return findings


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    validate = commands.add_parser("validate")
    validate.add_argument("bundle", type=Path)
    check = commands.add_parser("compare")
    repeat = commands.add_parser("reproduce", help="compare two independently captured Electron bundles")
    focus = commands.add_parser("reproduce-scene", help="compare two focused Electron captures of one scene")
    focus.add_argument("scene", choices=CONTRACT["scenes"])
    for command in (check, repeat, focus):
        for key in ("reference", "candidate", "report"):
            command.add_argument(key, type=Path)
    commands.add_parser("contract")
    args = parser.parse_args()
    try:
        if args.command == "contract":
            print((ROOT / "fixtures/scenes.json").read_text(encoding="utf-8-sig"), end="")
        elif args.command == "validate":
            manifest, frames = validate_bundle(args.bundle.resolve())
            print(f"{manifest['producer']}: {len(frames)} complete frames")
        else:
            producer = "native" if args.command == "compare" else "electron"
            scene = getattr(args, "scene", None)
            findings = compare(
                args.reference.resolve(), args.candidate.resolve(), args.report.resolve(), second_producer=producer, scene=scene,
            )
            total = 1 if scene else len(CONTRACT["scenes"])
            scope = f" for {scene}" if scene else ""
            print(f"{len(findings)} mismatched frames of {total}{scope}")
            return int(bool(findings))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
        print(f"Invalid parity run: {error}", file=sys.stderr)
        if isinstance(error, subprocess.CalledProcessError):
            print(error.stderr.decode(errors="replace"), file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
