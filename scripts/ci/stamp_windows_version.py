#!/usr/bin/env python3
"""Stamp the release build id into a packaged Windows GPUI executable's version resource.

The Windows build compiles ``packaging/pantheon.rc`` with a fixed placeholder as its
``ProductVersion`` (``HERMES_FORK_BUILD_ID`` in the workflow), so a commit that changes no Rust
input reuses the cached ``hermes-desktop-gpui.exe`` instead of recompiling the crate just for a
new version string. This replaces the placeholder's single UTF-16LE occurrence with the real
build id of the same length, which leaves every resource length and offset unchanged.

Fails closed: the placeholder must occur exactly once as UTF-16LE and never as ASCII (an ASCII
copy would mean code baked it somewhere the stamp cannot reach), and both ids must have the
same length and the build-id character set. The workflow then re-reads ``ProductVersion``.
"""

from __future__ import annotations

import argparse
import os
import re
from pathlib import Path

_ID = re.compile(r"[A-Za-z0-9.-]+")


class StampError(RuntimeError):
    pass


def stamp(data: bytes, placeholder: str, build_id: str) -> bytes:
    if not _ID.fullmatch(placeholder) or not _ID.fullmatch(build_id):
        raise StampError("placeholder and build id must be non-empty [A-Za-z0-9.-]")
    if len(placeholder) != len(build_id):
        raise StampError(f"build id {build_id!r} is not {len(placeholder)} characters like the placeholder")
    if placeholder.encode("ascii") in data:
        raise StampError("placeholder appears as ASCII outside the version resource")
    needle = placeholder.encode("utf-16-le")
    count = data.count(needle)
    if count != 1:
        raise StampError(f"expected exactly one UTF-16 placeholder, found {count}")
    return data.replace(needle, build_id.encode("utf-16-le"))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--placeholder", required=True)
    parser.add_argument("--build-id", required=True)
    args = parser.parse_args(argv)
    stamped = stamp(args.exe.read_bytes(), args.placeholder, args.build_id)
    tmp = args.exe.with_name(args.exe.name + ".stamp-tmp")
    tmp.write_bytes(stamped)
    os.replace(tmp, args.exe)
    print(f"stamp_windows_version: {args.exe.name} ProductVersion -> {args.build_id}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
