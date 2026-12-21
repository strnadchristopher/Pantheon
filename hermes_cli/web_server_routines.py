"""Profile-bound dashboard inventory and routine actions."""

import logging
import re
from typing import Literal

from fastapi import HTTPException
from pydantic import BaseModel, ConfigDict, Field

from cron import (
    routine_asks,
    routine_care,
    routine_repair,
    routine_outcomes as outcomes,
    routine_store as store,
    routine_webhooks,
    routines,
)
from hermes_cli.web_server_cron import (
    _cron_store_scope,
    _notify_cron_provider_for_profile,
    _routine_profile_home,
)

logger = logging.getLogger(__name__)
_CARE_ACTIONS = {"care", "budget", "undo"}


class RoutineAction(BaseModel):
    model_config = ConfigDict(extra="forbid")

    action: Literal[
        "pause",
        "resume",
        "keep",
        "notify",
        "lifetime",
        "dismiss",
        "care",
        "budget",
        "undo",
        "edit",
        "run",
        "repair",
        "ask",
    ]
    id: str = Field(min_length=1, max_length=512)
    value: str | None = Field(default=None, max_length=1024)


def _inventory(jobs, home, profile_name):
    cron = [job for job in jobs.list_jobs(True) if job["id"] != "unknown"]
    try:
        webhooks = routine_webhooks.inventory(home, profile_name)
    except Exception:
        logger.exception("Could not read webhook routine inventory")
        webhooks = []
    return cron, webhooks


def snapshot(profile: str | None):
    name, home = _routine_profile_home(profile)
    with _cron_store_scope(home) as jobs:
        return routines.snapshot(home, *_inventory(jobs, home, name))


def _find(rows, routine_id):
    return next((row for row in rows if row["id"] == routine_id), None)


def _dismiss(conn, item_id, cron, webhooks):
    row = conn.execute(
        "SELECT routine_id FROM routine_items WHERE id=?", (item_id,)
    ).fetchone()
    if row is None or _find(cron + webhooks, row["routine_id"]) is None:
        raise HTTPException(
            status_code=404, detail="Routine item no longer exists. Refresh Routines."
        )
    conn.execute(
        "UPDATE routine_items SET dismissed=1, ignored=0 WHERE id=?", (item_id,)
    )


def _preference(home, job, body):
    with store.ledger(home, write=True) as conn:
        if body.action == "notify":
            if body.value not in outcomes.NOTIFY:
                raise ValueError("Notify must be changes, failures, or off.")
            store.set_notify(conn, body.id, body.value)
            return
        if routines.is_once(job):
            raise ValueError(
                "One-shot routines use the cron schedule for their lifetime."
            )
        lifetime = body.value if body.action == "lifetime" else None
        if body.action == "lifetime" and lifetime not in (
            "ongoing",
            "review",
            "briefing",
        ):
            raise ValueError(
                "Lifetime must be ongoing, review, or briefing. Once is set by the schedule."
            )
        store.renew(conn, body.id, outcomes.utc_now(), lifetime)


def _care(job, body):
    value = body.value or ""
    if body.action == "care" and value not in ("on", "off"):
        raise ValueError("Care must be on or off.")
    if body.action == "budget" and not re.fullmatch(r"[0-9]{1,19}", value):
        raise ValueError(
            "Budget must be a monthly token limit in decimal, or 0 to remove it."
        )
    routine_care.act(job, body.action, value)


def _scheduler_action(home, jobs, body):
    # Pause and resume accept names on other surfaces. Keep this exact-ID check
    # under the write lock so a concurrently deleted ID cannot resolve to a name.
    with jobs._jobs_lock():
        job = jobs.get_job(body.id)
        updated = _update_schedule(jobs, job, body) if job else None
    if updated is None:
        raise HTTPException(
            status_code=404, detail="Routine no longer exists. Refresh Routines."
        )
    _notify_cron_provider_for_profile(None, home=home)


def _update_schedule(jobs, job, body):
    if body.action == "run":
        # Run now: the scheduler fires it on its next tick, outside the schedule.
        if job.get("state") == "completed":
            raise ValueError("This routine has finished. Create a new routine to run it again.")
        return jobs.trigger_job(body.id)
    if body.action == "pause":
        return jobs.pause_job(body.id, reason="Paused in Routines.")
    if body.action == "resume":
        return jobs.resume_job(body.id)
    if not body.value or not body.value.strip():
        raise ValueError("Enter a new cron schedule.")
    if job.get("state") == "completed":
        raise ValueError(
            "This routine has finished. Create a new routine to schedule another run."
        )
    return jobs.update_job(body.id, {"schedule": body.value.strip()})


def _apply(home, jobs, cron, webhooks, body):
    if body.action == "dismiss":
        with store.ledger(home, write=True) as conn:
            _dismiss(conn, body.id, cron, webhooks)
        return
    job = _find(cron, body.id)
    webhook = _find(webhooks, body.id)
    if job is None and webhook is None:
        raise HTTPException(
            status_code=404,
            detail="Routine not found in this profile. Refresh Routines.",
        )
    if webhook and body.action != "notify":
        raise ValueError(
            "Webhook routines are read-only. Change their schedule in webhook configuration."
        )
    if body.action in ("notify", "keep", "lifetime"):
        _preference(home, job or webhook, body)
    elif body.action == "repair":
        routine_repair.act(home, job, body.value or "")
    elif body.action == "ask":
        # "Done": the person handled it. If the condition is still there, the next run asks again.
        if not body.value or not routine_asks.clear(home, job["id"], key=body.value):
            raise ValueError("That request is already settled. Refresh Routines.")
    elif body.action in _CARE_ACTIONS:
        _care(job, body)
    else:
        _scheduler_action(home, jobs, body)


def action(profile: str | None, body: RoutineAction):
    name, home = _routine_profile_home(profile)
    with _cron_store_scope(home) as jobs:
        cron, webhooks = _inventory(jobs, home, name)
        try:
            _apply(home, jobs, cron, webhooks, body)
        except ValueError as exc:
            raise HTTPException(
                status_code=400, detail=outcomes.preview(str(exc))
            ) from exc
        return routines.snapshot(home, *_inventory(jobs, home, name))
