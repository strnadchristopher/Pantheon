"""Pantheon removed the Electron desktop client; nothing in the tree may still point at it.

The native GPUI client (apps/desktop-gpui) is Pantheon's only desktop client. A reference to a
removed path, package or harness is a bug waiting for the next release, so this guard scans every
tracked text file. Prose that documents a contract the backend still keeps with *installed*
Electron builds may name upstream's file, but must say so on the same line ("upstream ...").
Removed paths themselves are listed in pm/pantheon-removed-paths.txt, which `pantheon upstream`
uses to keep them out of every intake.
"""

import re
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]

# A path into the removed client (not apps/desktop-gpui), its installer or its parity harness,
# its packager, or its workspace package.
_REFERENCE = re.compile(
    r"apps[/\\]desktop(?![-\w])|apps[/\\]bootstrap-installer|tools[/\\]gpui-parity|electron-builder"
    r"|@hermes/desktop\b|--filter[ =]['\"]?hermes\.\.\.")
# Files that name removed paths on purpose.
_EXEMPT = {
    "pm/pantheon-removed-paths.txt",
    # Both rewrite the old fixture path inside a runner cached on the build hosts.
    "apps/desktop-gpui/scripts/archie.sh",
    "apps/desktop-gpui/scripts/lane-remote.sh",
    "tests/test_no_electron_client.py",
    "tests/hermes_cli/test_upstream_removed_paths.py",
}
# The vendored GPUI links to Microsoft pages whose address has the same words.
_EXEMPT_PREFIXES = ("contributors/", "apps/desktop-gpui/vendor/")


def _tracked_matches() -> list[str]:
    try:
        result = subprocess.run(
            ["git", "-C", str(ROOT), "grep", "-n", "-I", "-P", _REFERENCE.pattern, "--", "."],
            capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120, check=False)
    except (OSError, subprocess.SubprocessError):
        pytest.skip("git is unavailable")
    if result.returncode not in (0, 1):
        pytest.skip(f"not a git checkout: {result.stderr.strip()}")
    return result.stdout.splitlines()


def test_nothing_points_at_the_removed_electron_client():
    dangling = []
    for line in _tracked_matches():
        path, _, rest = line.partition(":")
        text = rest.partition(":")[2]
        if path in _EXEMPT or path.startswith(_EXEMPT_PREFIXES):
            continue
        if "upstream" in text.lower():
            continue
        dangling.append(line[:200])
    assert not dangling, (
        "References to the removed Electron client (fix them, or say 'upstream' on the line when it "
        "documents a contract installed Electron builds still use):\n" + "\n".join(dangling))


def test_removed_directories_are_gone_and_listed():
    for path in ("apps/desktop", "apps/bootstrap-installer", "tools/gpui-parity"):
        assert not (ROOT / path).exists() or not any((ROOT / path).rglob("*.*")), path
    listed = (ROOT / "pm/pantheon-removed-paths.txt").read_text(encoding="utf-8").splitlines()
    for prefix in ("apps/desktop/", "apps/bootstrap-installer/", "tools/gpui-parity/"):
        assert prefix in listed
