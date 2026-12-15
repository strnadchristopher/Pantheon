"""POSIX fd-readiness helper shared by the stdout drains and the PTY bridge.

``select.select()`` raises ``ValueError: filedescriptor out of range in select()``
once an fd reaches FD_SETSIZE (1024). A long-lived gateway/desktop process holds
that many open fds, and every drain swallowed that ValueError as "fd already
closed", silently discarding output (issue #94928).

``selectors.DefaultSelector`` (epoll on Linux, kqueue on macOS) has no FD_SETSIZE
ceiling. ``poll()`` is not the default: macOS ``poll()`` does not support device
fds and reports a PTY master as POLLNVAL, i.e. "ready" at once, so a PTY read loop
would spin a core. It stays the fallback because, unlike epoll/kqueue, it needs no
fd of its own.
"""

import ctypes
import errno
import os
import platform
import selectors
import stat
import sys
import time
from contextlib import closing, contextmanager

_MISSING = object()
# Universal Linux syscall number for pidfd_open(2) since Linux 5.3 on standard architectures.
# Shipped python-build-standalone binaries built against old glibc headers omit os.pidfd_open
# even though the running Linux kernel supports it.
_SYS_PIDFD_OPEN = 434
_PIDFD_SYSCALL_ARCHES = frozenset({
    "x86_64", "amd64", "aarch64", "arm64", "i386", "i686", "armv7l", "riscv64", "ppc64le", "s390x",
})
_LIBC_SYSCALL = None
_LIBC_SYSCALL_PROBED = False


def _linux_pidfd_open(pid: int) -> int:
    global _LIBC_SYSCALL, _LIBC_SYSCALL_PROBED
    if not _LIBC_SYSCALL_PROBED:
        _LIBC_SYSCALL_PROBED = True
        if sys.platform == "linux" and platform.machine().lower() in _PIDFD_SYSCALL_ARCHES:
            try:
                libc = ctypes.CDLL(None, use_errno=True)
                fn = libc.syscall
                fn.argtypes = [ctypes.c_long, ctypes.c_int, ctypes.c_uint]
                fn.restype = ctypes.c_int
                _LIBC_SYSCALL = fn
            except (OSError, AttributeError):
                _LIBC_SYSCALL = None
    if _LIBC_SYSCALL is None:
        raise OSError(errno.ENOSYS, "pidfd_open unavailable")
    ctypes.set_errno(0)
    fd = int(_LIBC_SYSCALL(_SYS_PIDFD_OPEN, int(pid), 0))
    if fd < 0:
        err = ctypes.get_errno() or errno.ENOSYS
        raise OSError(err, os.strerror(err))
    return fd


def _resolve_pidfd_open():
    # Distinguish an explicit patch ``os.pidfd_open = None`` (tests / --force-poll) from a Python
    # build that omitted ``os.pidfd_open`` because of older glibc headers.
    attr = os.__dict__.get("pidfd_open", _MISSING)
    if attr is None:
        return None
    if attr is not _MISSING:
        return attr
    if sys.platform == "linux":
        return _linux_pidfd_open
    return None


class FdWaiter:
    """Readability wait on one fd. Owns a selector (epoll/kqueue are fds themselves):
    create it once per reader lifetime and ``close()`` it when the reader is done."""

    def __init__(self, fd: int, selector_cls):
        self._selector = selector_cls()
        try:
            self._selector.register(fd, selectors.EVENT_READ)
        except BaseException:
            self._selector.close()
            raise

    def wait(self, timeout_s: float) -> bool:
        """True as soon as the fd is readable (EOF and hangup included), False when
        *timeout_s* elapses idle."""
        return bool(self._selector.select(max(timeout_s, 0)))

    def close(self) -> None:
        self._selector.close()


def open_fd_waiter(fd: int):
    """Return an :class:`FdWaiter` for *fd*, or None only when *fd* is closed/invalid
    and there is nothing to drain. Raises OSError when no safe wait exists."""
    try:
        return FdWaiter(fd, selectors.DefaultSelector)
    except ValueError:
        return None
    except OSError as exc:
        if exc.errno == errno.EBADF:
            return None
        # The selector itself could not be set up (EMFILE: the process is at its fd limit)
        # while the fd is still live. poll() needs no extra fd; never report that as EOF.
        # On macOS it is no wait at all for a device (PTY): raise rather than spin.
        if sys.platform == "darwin" and stat.S_ISCHR(os.fstat(fd).st_mode):
            raise
    return FdWaiter(fd, selectors.PollSelector)


@contextmanager
def process_exit_waiter(pid: int):
    """Watch for Linux child exit without reaping it or touching its stdout."""
    pidfd_open = _resolve_pidfd_open()
    if pidfd_open is None:
        yield None
        return
    try:
        fd = pidfd_open(pid)
    except OSError:
        # Older kernels, syscall filters and exhausted descriptors can all refuse pidfds.
        yield None
        return
    try:
        # poll needs no second descriptor. Process exit makes a pidfd readable.
        with closing(FdWaiter(fd, selectors.PollSelector)) as waiter:
            def wait_for_exit(timeout: float) -> bool | None:
                """Return readiness, or None if the interval used sleep instead."""
                try:
                    return waiter.wait(timeout)
                except OSError:
                    # A readiness failure cannot abandon a running command.
                    time.sleep(timeout)
                    return None

            yield wait_for_exit
    finally:
        os.close(fd)
