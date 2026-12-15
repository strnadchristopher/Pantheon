"""``/restart --force``: restart now, even with live turns, and say what that interrupts.

A plain ``/restart`` is "restart when idle" (``restart_when_idle``): it never interrupts anything,
so with a long turn running it can wait indefinitely. The force path is the escalation the updater's
``pause-for-update {"force": true}`` already uses (``restart_when_idle.force_restart``): live turns
are interrupted with the restart cause, settle ``interrupted`` with their transcripts flushed, and
``session_restart_resume`` continues a person's interrupted turn after the new process boots.

The one refusal is an install in progress: the updater owns the checkout and pauses the gateway
itself, and a relaunch mid-install would start a half-written tree.
"""
from __future__ import annotations

import logging

from agent.i18n import t

logger = logging.getLogger("gateway.run")

_FORCE_ARGS = frozenset({"--force", "force", "-f", "now", "--now"})


def force_requested(args: str | None) -> bool:
    """True when the ``/restart`` arguments ask to stop live work now."""
    return any(word.lower() in _FORCE_ARGS for word in str(args or "").split())


def _install_running() -> bool:
    try:
        from hermes_cli.update_lock import update_in_progress
        return update_in_progress()
    except Exception:  # a probe failure must not block an operator's recovery restart
        logger.debug("update_in_progress probe failed; allowing force restart", exc_info=True)
        return False


def force_refusal(runner) -> str | None:
    """The reply refusing a force restart, or None when it may proceed."""
    if _install_running():
        return t("gateway.restart.force_install_running")
    if getattr(runner, "_stop_task", None) is not None:
        return t("gateway.restart.in_progress")
    return None


def affected_work(runner) -> tuple[int, int]:
    """``(running turns, background jobs)`` a force restart interrupts right now."""
    from gateway.restart_when_idle import background_units
    try:
        background = len(background_units(runner))
    except Exception:  # a count for the reply must never block the restart itself
        logger.debug("Could not count background jobs for a force restart", exc_info=True)
        background = 0
    return runner._running_agent_count(), background


def handle_force_restart(runner) -> str:
    """Escalate (or start) the restart so it stops live work now; returns the reply naming the cost."""
    from gateway.restart import is_container_restart_context, is_gateway_supervisor_process
    from gateway.restart_when_idle import force_restart
    turns, background = affected_work(runner)
    via_service = is_gateway_supervisor_process() or is_container_restart_context()
    force_restart(runner, detached=not via_service, via_service=via_service)
    logger.warning("Force restart requested: interrupting %d running turn(s) and %d background job(s)",
                   turns, background)
    if not turns and not background:
        return t("gateway.restart.force_idle")
    return t("gateway.restart.force_interrupting", turns=turns, background=background)
