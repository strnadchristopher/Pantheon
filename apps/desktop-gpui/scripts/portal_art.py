#!/usr/bin/env python3
"""Prepare native assets from the fork's source fonts and avatar sheet."""
import argparse
from contextlib import ExitStack
import ctypes as c
from ctypes.util import find_library
from pathlib import Path
import subprocess


def library(name):
    path = find_library(name)
    if not path:
        raise RuntimeError(f"Missing packaged {name} library")
    return c.CDLL(path)


def font_instance(data, axes):
    hb, subset = library("harfbuzz"), library("harfbuzz-subset")
    ptr, uint = c.c_void_p, c.c_uint
    bindings = [
        (hb, "hb_blob_create", ptr, [ptr, uint, c.c_int, ptr, ptr]),
        (hb, "hb_blob_destroy", None, [ptr]),
        (hb, "hb_face_create", ptr, [ptr, uint]),
        (hb, "hb_face_destroy", None, [ptr]),
        (hb, "hb_face_reference_blob", ptr, [ptr]),
        (hb, "hb_blob_get_data", ptr, [ptr, c.POINTER(uint)]),
        (subset, "hb_subset_input_create_or_fail", ptr, []),
        (subset, "hb_subset_input_destroy", None, [ptr]),
        (subset, "hb_subset_input_keep_everything", None, [ptr]),
        (subset, "hb_subset_input_pin_axis_location", c.c_int, [ptr, ptr, uint, c.c_float]),
        (subset, "hb_subset_or_fail", ptr, [ptr, ptr]),
    ]
    for lib, name, result, inputs in bindings:
        function = getattr(lib, name)
        function.restype = result
        function.argtypes = inputs

    def owned(stack, value, destroy):
        if not value:
            raise RuntimeError("HarfBuzz could not instantiate the font")
        stack.callback(destroy, value)
        return value

    with ExitStack() as stack:
        blob = owned(stack, hb.hb_blob_create(data, len(data), 0, None, None), hb.hb_blob_destroy)
        face = owned(stack, hb.hb_face_create(blob, 0), hb.hb_face_destroy)
        inputs = owned(stack, subset.hb_subset_input_create_or_fail(), subset.hb_subset_input_destroy)
        subset.hb_subset_input_keep_everything(inputs)
        for tag, value in axes.items():
            if not subset.hb_subset_input_pin_axis_location(inputs, face, int.from_bytes(tag, "big"), value):
                raise RuntimeError(f"The source font does not have axis {tag.decode()}")
        result = owned(stack, subset.hb_subset_or_fail(face, inputs), hb.hb_face_destroy)
        binary = owned(stack, hb.hb_face_reference_blob(result), hb.hb_blob_destroy)
        length = uint()
        raw = hb.hb_blob_get_data(binary, c.byref(length))
        if not raw or not length.value:
            raise RuntimeError("Empty font instance")
        return c.string_at(raw, length.value)


def default_orb(sheet):
    # agent-orb.css: default sprite cell 30, 1.07x scale, blue lighten overlay.
    grid, index = 16, 30
    width, height = map(int, subprocess.check_output(
        ["magick", "identify", "-ping", "-format", "%w %h", sheet], timeout=20,
    ).split())
    if width != height or width % grid:
        raise ValueError("Expected the fork's square avatar sheet with a 16x16 grid")
    cell = width // grid
    inner = round(cell / 1.07)
    return subprocess.check_output([
        "magick", sheet, "-crop", f"{cell}x{cell}+{index % grid * cell}+{index // grid * cell}",
        "+repage", "-gravity", "center", "-crop", f"{inner}x{inner}+0+0", "+repage",
        "(", "+clone", "-fill", "#0000f2", "-colorize", "100", ")",
        "-compose", "Lighten", "-composite", "PNG24:-",
    ], timeout=20)


def usage_lattice(source):
    # Usage-stats CSS puts a 291px image at -152.8px, centred vertically.
    # The 300px card's mask holds through 4% and fades to zero at 22%.
    width, height = 66, 291
    rgb = subprocess.check_output([
        "magick", source, "-resize", "291x291", "-crop", "66x291+153+0", "+repage",
        "-depth", "8", "RGB:-",
    ], timeout=20)
    if len(rgb) != width * height * 3:
        raise ValueError("Unexpected settings lattice dimensions")
    rgba = bytearray()
    for offset in range(0, len(rgb), 3):
        x = (offset // 3) % width
        strength = 0.8 * max(0, min(1, (66 - x) / (66 - 12)))
        rgba.extend(max(channel, base) for channel, base in zip(rgb[offset:offset + 3], (18, 18, 42)))
        rgba.append(round(strength * 255))
    return subprocess.check_output([
        "magick", "-size", f"{width}x{height}", "-depth", "8", "RGBA:-", "PNG32:-",
    ], input=rgba, timeout=20)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop_source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    for family, weights, axes in (("Oswald", [300], {}), ("MonaSans", [400, 500, 600], {b"wdth": 100})):
        data = (args.desktop_source / "fonts" / f"{family}.ttf").read_bytes()
        for weight in weights:
            content = font_instance(data, {**axes, b"wght": weight})
            with (args.destination / f"{family}-{weight}.ttf").open("xb") as output:
                output.write(content)
    orb = default_orb(args.desktop_source / "assets/agent-avatars-sheet.avif")
    with (args.destination / "default-orb.png").open("xb") as output:
        output.write(orb)
    lattice = usage_lattice(args.desktop_source / "assets/settings-agent-lattice.avif")
    with (args.destination / "usage-lattice.png").open("xb") as output:
        output.write(lattice)


if __name__ == "__main__":
    main()
