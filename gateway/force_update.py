"""The mark a forced backend update leaves in the Hermes root while it swaps the gateway.

A person who presses Force update accepts that running turns are cut and wants every one of them
continued. The update's detached worker writes this file before it stops the gateway and removes it
once the backend is back, so the rule reaches each process that settles or recovers a turn in between:
the one being stopped, a new version that never got healthy, and the version put back after it.
``session_restart_resume`` applies it to turns, ``kept_processes`` to background jobs, and
``stuck_loop_counts`` leaves such a stop out of its strikes.

A person's "restart now" (``begin_restart``) leaves the same mark, written by the gateway being stopped,
so the same turns and jobs carry over. Unlike an update it still counts: each cut spends a continuation's
attempt and a stuck-loop strike (``update_running`` is None), so a turn that keeps restarting the gateway
stops being resumed.

The mark expires on its own: a worker that dies cannot leave ordinary restarts under this rule.
"""
from __future__ import annotations

import contextlib
import json
import os
import tempfile
import time
from pathlib import Path

FILE = 'force-update.json'
RESTART_PREFIX = 'restart:'
# Covers the stop, the supervisor's relaunch and boot recovery of every profile.
RESTART_TTL_S = 180.0


def _root(home=None) -> Path:
    from hermes_constants import get_default_hermes_root
    return get_default_hermes_root(home=home)


def begin(run_id: str, seconds: float, *, home=None) -> None:
    root = _root(home)
    fd, tmp = tempfile.mkstemp(dir=root, prefix=FILE)
    try:
        with os.fdopen(fd, 'w', encoding='utf-8') as output:
            json.dump({'run_id': run_id, 'until': time.time() + seconds}, output)
        os.replace(tmp, root / FILE)
    except BaseException:
        with contextlib.suppress(OSError):
            os.unlink(tmp)
        raise


def begin_restart() -> None:
    """Mark a person's immediate restart. An update already in progress keeps its own mark."""
    if update_running() is None:
        begin(f'{RESTART_PREFIX}{os.getpid()}', RESTART_TTL_S)


def end(run_id: str, *, home=None) -> None:
    """Remove this run's mark; a later run's stays."""
    if running(home=home) == run_id:
        with contextlib.suppress(OSError):
            (_root(home) / FILE).unlink()


def running(*, home=None) -> str | None:
    """The run id of the forced update or immediate restart in progress, or None."""
    try:
        mark = json.loads((_root(home) / FILE).read_text(encoding='utf-8-sig'))
        return str(mark['run_id']) if time.time() < float(mark['until']) else None
    except (OSError, ValueError, KeyError, TypeError):
        return None


def update_running(*, home=None) -> str | None:
    """The run id of a forced update in progress; None during a person's immediate restart."""
    run_id = running(home=home)
    return None if run_id is None or run_id.startswith(RESTART_PREFIX) else run_id


def kept_processes(registry) -> frozenset:
    """Ids of the background jobs a forced stop leaves running: one in a systemd scope of its own outlives
    the gateway being replaced, and the next one takes it back. Empty at any other time."""
    if running() is None:
        return frozenset()
    with registry._lock:
        return frozenset(s.id for s in registry._running.values() if s.systemd_unit and not s.exited)
