from __future__ import annotations

from pathlib import Path

import pytest

from scripts.ci.stamp_windows_version import StampError, main, stamp

PLACEHOLDER = "PANTHEON-BUILD-ID-SLOT-000"
BUILD = "20261211.1643-d8128e2bb1d4"


def _exe(*parts: bytes) -> bytes:
    return b"MZ\x90\x00" + b"\x00".join(parts) + b"\x00tail"


def test_replaces_the_single_utf16_placeholder_in_place(tmp_path: Path) -> None:
    exe = tmp_path / "hermes-desktop-gpui.exe"
    exe.write_bytes(_exe(b"code", PLACEHOLDER.encode("utf-16-le"), b"more"))
    assert main([str(exe), "--placeholder", PLACEHOLDER, "--build-id", BUILD]) == 0
    out = exe.read_bytes()
    assert out == _exe(b"code", BUILD.encode("utf-16-le"), b"more")
    assert not list(tmp_path.glob("*.stamp-tmp"))


@pytest.mark.parametrize(
    ("data", "build", "message"),
    [
        (_exe(b"none"), BUILD, "found 0"),
        (_exe(PLACEHOLDER.encode("utf-16-le"), PLACEHOLDER.encode("utf-16-le")), BUILD, "found 2"),
        (_exe(PLACEHOLDER.encode("utf-16-le"), PLACEHOLDER.encode("ascii")), BUILD, "ASCII"),
        (_exe(PLACEHOLDER.encode("utf-16-le")), BUILD[:-1], "characters"),
        (_exe(PLACEHOLDER.encode("utf-16-le")), BUILD[:-1] + "/", "A-Za-z0-9"),
    ],
)
def test_fails_closed(data: bytes, build: str, message: str) -> None:
    with pytest.raises(StampError, match=message):
        stamp(data, PLACEHOLDER, build)
