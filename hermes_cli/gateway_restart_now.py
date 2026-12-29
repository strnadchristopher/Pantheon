"""``gateway restart`` restarts now: ask the live gateway to stop its work, not to wait for idle.

SIGUSR1 means "restart when idle" (``gateway.restart_when_idle``), which on a busy host may never
happen, so answering Y to "Interrupt them and restart?" still waited half an hour. The control
socket's forced pause stops live work at once, records interrupted turns for the next process to
continue, and exits for the service manager to relaunch.
"""
from __future__ import annotations

import logging
import sys
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager

logger = logging.getLogger(__name__)

# The gateway's verb handler may take 5s to answer from a busy event loop.
_ACK_TIMEOUT_S = 8.0
# How long to wait for the relaunched gateway to say which build it runs.
_BUILD_TIMEOUT_S = 60.0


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


def _short(build: str | None) -> str:
    return "unknown" if not build else build[:12] if len(build) == 40 else build


def restart_command(args, restart: Callable) -> None:
    """``gateway restart``: the same build again, or with ``--latest`` the newest staged one. Names both builds."""
    with clean_interrupt():
        if getattr(args, "latest", False):
            _switch(args)
            return
        from gateway.status import get_running_pid
        from hermes_cli.fork_runtime_update import running_commit

        pid = get_running_pid()
        before = running_commit() if pid else None
        restart(args)
        if pid:
            _report_restart(pid, before)


def _report_restart(old_pid: int, before: str | None) -> None:
    from gateway.status import get_running_pid
    from hermes_cli import fork_runtime_release as release
    from hermes_cli.fork_runtime_update import newest_staged

    deadline = time.monotonic() + _BUILD_TIMEOUT_S
    while not (after := release._running_gateway_identity().get("sha")) or get_running_pid() in (None, old_pid):
        if time.monotonic() >= deadline:
            print(f"Build before: {_short(before)}. The new process has not reported its build yet.\n"
                  "  Check it with: pantheon gateway status")
            return
        time.sleep(0.5)
    print(f"Build before: {_short(before)}. Build now: {_short(after)}.")
    staged = newest_staged(release.release_root().resolve())
    if staged and staged.commit != after:
        print(f"Build {_short(staged.build)} is staged. Switch to it with: pantheon gateway restart --latest")


def _switch(args) -> None:
    from hermes_cli import fork_runtime_release as release
    from hermes_cli.fork_runtime_update import read_job, start_switch
    from hermes_cli.gateway import _refuse_from_inside_gateway, print_error
    from hermes_cli.gateway_lifecycle_guards import refuse_while_sessions_live

    _refuse_from_inside_gateway("restart", "restart loops")
    refuse_while_sessions_live("restart", args)
    started = start_switch()
    before = _short(started["before"])
    if started.get("current"):
        print(f"Build {before} is running, and nothing newer is staged. Nothing was restarted.")
        return
    if not started["ok"]:
        print_error(f"{started['message']} Build {before} is still running.")
        sys.exit(1)
    print(f"Switching from build {before} to {_short(started['build'])}. Interrupted chats continue afterwards...")
    root = release.release_root().resolve()
    while (job := read_job(root) or {}).get("state") == "running":
        time.sleep(1)
    result = job.get("result") or {}
    now = _short(release._running_gateway_identity().get("sha"))
    if job.get("state") != "done":
        print_error(f"{job.get('error') or 'The switch did not finish.'} Build before: {before}. Build now: {now}.")
        sys.exit(1)
    print(f"Build before: {before}. Build now: {now}.")
    print(f"{len(result.get('continued') or [])} chat(s) continued.")
    for name in result.get("not_continued") or []:
        print(f"  Did not continue: {name}")


@contextmanager
def clean_interrupt() -> Iterator[None]:
    """Ctrl+C while waiting ends the command with a plain sentence instead of a traceback."""
    try:
        yield
    except KeyboardInterrupt:
        print("\nStopped waiting. A restart that was already requested still goes ahead.\n"
              "  Check it with: pantheon gateway status")
        sys.exit(130)
