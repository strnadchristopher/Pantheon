"""``gateway restart`` restarts now: ask the live gateway to stop its work, not to wait for idle.

SIGUSR1 means "restart when idle" (``gateway.restart_when_idle``), which on a busy host may never
happen, so answering Y to "Interrupt them and restart?" still waited half an hour. The control
socket's forced pause stops live work at once, records interrupted turns for the next process to
continue, and exits for the service manager to relaunch.
"""
from __future__ import annotations

import logging
import sys
from collections.abc import Iterator
from contextlib import contextmanager

logger = logging.getLogger(__name__)

# The gateway's verb handler may take 5s to answer from a busy event loop.
_ACK_TIMEOUT_S = 8.0


def request_restart_now(pid: int) -> bool:
    """True once gateway ``pid`` has agreed to stop its live work and exit for its supervisor.

    False when no gateway answers, another process answers, or it predates the forced restart; the
    caller then falls back to SIGUSR1.
    """
    from gateway.control_socket import pause_gateway_for_update
    from hermes_constants import get_hermes_home

    try:
        ack = pause_gateway_for_update(get_hermes_home(), timeout=_ACK_TIMEOUT_S, force=True)
    except Exception:  # an unreachable socket must not cost the user the signal fallback
        logger.debug("Immediate restart request failed; falling back to SIGUSR1", exc_info=True)
        return False
    if not isinstance(ack, dict) or ack.get("pid") != pid or ack.get("force") is not True:
        return False
    return bool(ack.get("pausing") or ack.get("already_stopping"))


def restart_now_wait_budget() -> float:
    """Seconds a forced stop may take to exit: no idle wait and no drain, only teardown."""
    from gateway.restart import resolve_restart_exit_wait_budget

    return resolve_restart_exit_wait_budget(0.0, 0.0, 0.0)


def stop_for_restart(pid: int, *, now: str, drain: str) -> tuple[bool, float]:
    """Stop gateway ``pid`` so its supervisor relaunches it: ``(exited, seconds allowed)``.

    ``now`` is printed when it agreed to stop at once; ``drain`` (``{budget}`` = seconds) when it only
    takes SIGUSR1. Both are printed before the wait: surfaces with no other feedback, the desktop
    updater most of all, read silence as "update stuck" (#44515). Never a bare SIGTERM: that leaves
    ``restart_requested`` False, so the gateway exits 1 instead of 75, reports itself as shutting down
    and loses the resume_pending handoff. The SIGUSR1 budget covers the idle wait and the drain (#77184).
    """
    from hermes_cli import gateway as gw
    from hermes_cli.update_cmd_drain_report import drain_progress_reporter

    if request_restart_now(pid):
        budget = restart_now_wait_budget()
        print(now)
        return gw._wait_for_pid_exit(pid, budget), budget
    budget = gw._get_restart_exit_wait_budget()
    print(drain.format(budget=f"{budget:.0f}"))
    return gw._graceful_restart_via_sigusr1(
        pid, budget, on_progress=drain_progress_reporter(budget_s=budget)), budget


@contextmanager
def clean_interrupt() -> Iterator[None]:
    """Ctrl+C while waiting ends the command with a plain sentence instead of a traceback."""
    try:
        yield
    except KeyboardInterrupt:
        print("\nStopped waiting. A restart that was already requested still goes ahead.\n"
              "  Check it with: pantheon gateway status")
        sys.exit(130)
