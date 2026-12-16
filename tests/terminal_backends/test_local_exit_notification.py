import errno
import os
import subprocess
import sys

import pytest

from terminal_backends.fd_wait import process_exit_waiter
from terminal_backends.local import LocalEnvironment


@pytest.mark.platforms("linux")
def test_exit_notification_wakes_without_reaping():
    child = subprocess.Popen(
        [sys.executable, "-c", "import sys; sys.stdin.read(); sys.exit(7)"],
        stdin=subprocess.PIPE,
    )
    try:
        with process_exit_waiter(child.pid) as wait_for_exit:
            if wait_for_exit is None:
                pytest.skip("pidfd unavailable on this Linux host")
            assert not wait_for_exit(0)
            child.stdin.close()
            assert wait_for_exit(5)
            assert child.returncode is None
            assert child.poll() == 7
    finally:
        if child.poll() is None:
            child.kill()
        child.wait()
        child.stdin.close()


@pytest.mark.platforms("linux")
def test_denied_pidfd_falls_back_without_replaying_command(tmp_path, monkeypatch):
    attempts = []

    def deny_pidfd(pid):
        attempts.append(pid)
        raise PermissionError(errno.EPERM, "pidfd denied")

    monkeypatch.setattr(os, "pidfd_open", deny_pidfd, raising=False)
    env = LocalEnvironment(cwd=str(tmp_path))
    try:
        before = len(attempts)
        first = env.execute("printf hit >> side-effect; export STICKY_MARKER=ready; false")
        second = env.execute('printf "%s\\n" "$STICKY_MARKER"; cat side-effect')
    finally:
        env.cleanup()

    assert len(attempts) == before + 2
    assert first["returncode"] == 1
    assert second["returncode"] == 0
    assert second["output"] == "ready\nhit"


@pytest.mark.platforms("linux")
def test_linux_syscall_pidfd_fallback_when_os_pidfd_open_absent(monkeypatch):
    """Shipped python-build-standalone builds omit os.pidfd_open; SYS_pidfd_open still wakes."""
    if "pidfd_open" in os.__dict__:
        monkeypatch.delattr(os, "pidfd_open")
    child = subprocess.Popen(
        [sys.executable, "-c", "import sys; sys.stdin.read(); sys.exit(9)"],
        stdin=subprocess.PIPE,
    )
    try:
        with process_exit_waiter(child.pid) as wait_for_exit:
            assert wait_for_exit is not None, "Linux SYS_pidfd_open fallback did not activate"
            assert not wait_for_exit(0)
            child.stdin.close()
            assert wait_for_exit(5)
            assert child.returncode is None
            assert child.poll() == 9
    finally:
        if child.poll() is None:
            child.kill()
        child.wait()
        child.stdin.close()


@pytest.mark.platforms("linux")
def test_explicit_none_pidfd_open_disables_syscall_fallback(monkeypatch):
    """Explicit os.pidfd_open = None (used by --force-poll & polling tests) stays polling."""
    monkeypatch.setattr(os, "pidfd_open", None, raising=False)
    child = subprocess.Popen(
        [sys.executable, "-c", "import sys; sys.stdin.read()"],
        stdin=subprocess.PIPE,
    )
    try:
        with process_exit_waiter(child.pid) as wait_for_exit:
            assert wait_for_exit is None
    finally:
        child.stdin.close()
        child.wait()
