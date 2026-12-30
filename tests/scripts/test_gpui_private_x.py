"""UI journeys start their own X server. It must never reach the X displays of the person at the machine."""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[2] / "apps" / "desktop-gpui" / "scripts"
# A machine of its own for each test: private /tmp and network, so the real displays are never involved.
MACHINE = ["bwrap", "--die-with-parent", "--dev-bind", "/", "/", "--unshare-net", "--perms", "1777", "--tmpfs", "/tmp"]


def _bwrap_works() -> bool:
    # private-x sandboxes inside the test's sandbox. Ubuntu's AppArmor allows the outer one and
    # refuses the inner, so the probe has to nest too.
    return bool(shutil.which("bwrap")) and subprocess.run(
        [*MACHINE, "bwrap", "--dev-bind", "/", "/", "--unshare-net", "true"],
        capture_output=True, timeout=20, check=False).returncode == 0


needs_bwrap = pytest.mark.skipif(
    not _bwrap_works(), reason="needs bubblewrap able to create nested user namespaces")

# A desktop on :1 with no lock file: the state in which Gamescope took over a real one.
DESKTOP = """
import os, socket, subprocess, sys
os.mkdir("/tmp/.X11-unix")
path = socket.socket(socket.AF_UNIX); path.bind("/tmp/.X11-unix/X1"); path.listen()
abstract = socket.socket(socket.AF_UNIX); abstract.bind("\\0/tmp/.X11-unix/X1"); abstract.listen()
before = os.stat("/tmp/.X11-unix/X1")
run = subprocess.run(sys.argv[1:], check=False)
after = os.stat("/tmp/.X11-unix/X1")
assert (before.st_ino, before.st_mtime_ns) == (after.st_ino, after.st_mtime_ns), "the display was replaced"
assert os.listdir("/tmp/.X11-unix") == ["X1"], os.listdir("/tmp/.X11-unix")
assert not os.path.exists("/tmp/.X1-lock"), "a lock file was left behind"
sys.exit(run.returncode)
"""
# What an X server does with a display whose lock file is missing.
CLAIM = "rm -f /tmp/.X11-unix/X1; touch /tmp/.X1-lock /tmp/.X11-unix/X1; rm /tmp/.X11-unix/X1"


def _on_a_desktop(*argv: str, env: dict[str, str] | None = None,
                  binds: tuple[str, ...] = ()) -> subprocess.CompletedProcess[str]:
    return subprocess.run([*MACHINE, *binds, "python3", "-c", DESKTOP, *argv], env=env,
                          capture_output=True, text=True, timeout=60, check=False)


@needs_bwrap
def test_an_x_server_cannot_touch_the_desktops_display():
    assert "FileNotFoundError" in _on_a_desktop("sh", "-c", CLAIM).stderr  # the harm is real without it
    run = _on_a_desktop("bash", str(SCRIPTS / "private-x"), "--", "sh", "-c", f"{CLAIM}; exit 7")
    assert run.returncode == 7, run.stderr


@needs_bwrap
@pytest.mark.parametrize("leak", ["--dev-bind / / --unshare-net", "--dev-bind / / --perms 1777 --tmpfs /tmp"],
                         ids=["the real /tmp", "the real abstract sockets"])
def test_a_visible_display_stops_the_run_before_launch(tmp_path: Path, leak: str):
    broken = tmp_path / "bin" / "bwrap"  # a sandbox that isolates only half of it
    broken.parent.mkdir()
    broken.write_text(f"""#!/usr/bin/env bash
while [ "$1" != bash ]; do shift; done
exec {shutil.which('bwrap')} {leak} --dir /tmp/.X11-unix -- "$@"
""", encoding="utf-8")
    broken.chmod(0o755)
    env = dict(os.environ, PATH=f"{broken.parent}:{os.environ['PATH']}")
    ran = tmp_path / "ran"
    binds = ("--bind", str(tmp_path), str(tmp_path))
    argv = [shutil.which("bwrap"), *MACHINE[1:], *binds, "python3", "-c", DESKTOP,
            "bash", str(SCRIPTS / "private-x"), "--", "touch", str(ran)]
    run = subprocess.run(argv, env=env, capture_output=True, text=True, timeout=60, check=False)
    assert run.returncode == 97, run.stderr
    assert "X DISPLAYS OF THIS MACHINE ARE VISIBLE" in run.stderr
    assert not ran.exists()


@needs_bwrap
def test_a_kept_path_under_tmp_is_shared_and_the_socket_directory_never_is():
    private_x = str(SCRIPTS / "private-x")
    run = _on_a_desktop("bash", "-c", f"mkdir /tmp/out /tmp/other; bash {private_x} --keep /tmp/out -- "
                        "sh -c 'ls /tmp; touch /tmp/out/made'; test -e /tmp/out/made")
    assert (run.returncode, run.stdout) == (0, "out\n"), run.stderr
    for shared in ("/tmp", "/tmp/.X11-unix"):
        assert _on_a_desktop("bash", private_x, "--keep", shared, "--", "true").returncode == 97


@pytest.mark.skipif(os.name == "nt", reason="the launcher is POSIX shell")
def test_without_bwrap_nothing_is_started(tmp_path: Path):
    (tmp_path / "bash").symlink_to(shutil.which("bash") or "/bin/bash")
    run = subprocess.run([str(tmp_path / "bash"), str(SCRIPTS / "private-x"), "--", "echo", "started"],
                         env={"PATH": str(tmp_path)}, capture_output=True, text=True, timeout=20, check=False)
    assert (run.returncode, run.stdout) == (97, "")
