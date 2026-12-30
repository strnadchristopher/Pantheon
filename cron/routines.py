"""Routine snapshot projection over the profile's scheduler inventory and ledger."""

import logging
from datetime import datetime, timedelta

from cron import (
    routine_asks, routine_care, routine_outcomes as outcomes, routine_repair, routine_store as store, routine_titles,
    schedule_words,
)

logger = logging.getLogger(__name__)
_REVIEW_PERIOD = timedelta(days=30)
_IGNORED_PERIOD = timedelta(days=7)
_CHANGE_PERIOD = timedelta(days=14)
_BRIEFING_PERIOD = timedelta(days=7)


def is_once(job: dict) -> bool:
    schedule = job.get("schedule")
    repeat = job.get("repeat")
    return (isinstance(schedule, dict) and schedule.get("kind") == "once") or (
        isinstance(repeat, dict) and repeat.get("times") == 1
    )


def _mode(job: dict) -> str:
    if job.get("no_agent"):
        return "script"
    if any(job.get(field) for field in ("script", "monitor_script", "monitor_url")):
        return "gated"
    return "agent"


def _state(job: dict, last) -> str:
    if job.get("live_execution"):
        return "running"
    state = job.get("state")
    if state == "completed":
        return "finished"
    if state == "paused" or job.get("paused_at"):
        return "paused"
    last_status = job.get("last_status")
    if (
        state == "error"
        or last_status in ("error", "blocked_config")
        or (not last_status and last and last["status"] == "failure")
    ):
        return "error"
    return "active" if job.get("enabled", True) else "paused"


def _date_after(at: str, period: timedelta) -> str:
    return (datetime.fromisoformat(at) + period).isoformat(timespec="microseconds")


def _review_reason(conn, row, renewed_at, now):
    if row["state"] in ("paused", "finished", "running"):
        return None
    if row["lifetime"] == "review" and row["review_at"] <= now:
        return "Review whether this routine is still useful."
    if row["lifetime"] == "briefing" and row["notify"] == "changes":
        briefing = store.item(conn, row["id"], "briefing")
        if (
            briefing
            and not briefing["dismissed"]
            and (
                briefing["ignored"] >= 2
                or _date_after(max(briefing["at"], renewed_at or ""), _IGNORED_PERIOD)
                <= now
            )
        ):
            return "Recent briefings haven’t been dismissed. Keep this routine?"
    if row["lifetime"] == "ongoing":
        expected = row["next_at"] or (
            row["last_at"] if row["state"] == "error" else None
        )
        if (
            expected
            and _date_after(max(expected, renewed_at or ""), _IGNORED_PERIOD) <= now
        ):
            return "This routine is overdue. Review its schedule and recent runs."
    return None


def _routine(conn, job, event, now):
    routine_id = job["id"]
    prefs = store.preferences(conn, routine_id)
    last = store.latest_outcome(conn, routine_id)
    job_last_at = outcomes.instant(job.get("last_run_at"))
    if last and job_last_at and job_last_at > last["at"]:
        last = None
    lifetime = prefs.get("lifetime") or job.get("routine_lifetime")
    notify = prefs.get("notify") or job.get("routine_notify")
    if event or lifetime not in outcomes.LIFETIMES or lifetime == "once":
        lifetime = "ongoing"
    if not event and is_once(job):
        lifetime = "once"
    title = routine_titles.title_for(job) if not event else job["name"]
    row = dict(
        id=routine_id,
        name=outcomes.preview(title, 120) or "Routine",
        slug=job["name"],
        about=None if event else routine_titles.about_for(job),
        source="webhook" if event else "cron",
        schedule=outcomes.preview(job["schedule_display"], 180) or "Unknown schedule",
        state=_state(job, last),
        mode="event" if event else _mode(job),
        lifetime=lifetime,
        notify=notify if notify in outcomes.NOTIFY else "changes",
        origin_session_id=job.get("origin_session_id") or job.get("creator_session_id"),
        last_at=last["at"] if last else job_last_at,
        next_at=outcomes.instant(job.get("next_run_at")),
        last_result=last["summary"]
        if last
        else outcomes.preview(job.get("last_error")),
        history=store.history(conn, routine_id),
    )
    if row["state"] in ("paused", "error"):
        why = (
            job.get("paused_reason")
            if row["state"] == "paused"
            else job.get("last_error")
        )
        row["why"] = outcomes.preview(why) or (
            "Paused"
            if row["state"] == "paused"
            else (last["summary"] if last else "Run failed.")
        )
    if not event:
        _apply_review(conn, row, job, prefs.get("renewed_at"), now)
    row["schedule_text"] = ("When its webhook is called" if event
                            else schedule_words.describe(job.get("schedule_display")))
    row["asks"] = routine_asks.open_asks(conn, routine_id)
    if not event:
        row["repair"] = routine_repair.snapshot(conn, job)
    row["needs_you"] = needs_you(row, now=now, retries_soon=not event and routine_repair.retries_soon(job))
    return row


def needs_you(row: dict, *, now: str | None = None, retries_soon: bool = False) -> dict | None:
    """Why this routine needs the person now, or None: an open ask (``ask``: a plain subject, what to
    do, and buttons), a failed run nobody is fixing (``failed``) or a decision it raised (``review``).
    The gateway adds ``question`` and ``approval`` while a run waits on them. ``reason`` is always
    plain words: the raw error stays in ``why`` for the routine's details."""
    if row.get("asks"):
        ask = row["asks"][0]
        hours = routine_asks.remind_hours()
        return {"kind": "ask", "key": ask["key"], "subject": ask["subject"], "body": ask["body"],
                "reason": ask["body"], "actions": ask["actions"], "source": ask["source"],
                "note": ask.get("note"), "at": ask["opened_at"],
                "reminder": routine_asks.reminder(ask["opened_at"], now or outcomes.utc_now(), hours)}
    repair = row.get("repair") or {}
    if (row["state"] == "error" and not retries_soon
            and repair.get("status") not in ("investigating", "verifying")):
        title = row.get("name") or "This routine"
        return {"kind": "failed", "subject": f"“{title}” stopped working",
                "body": "Open it to see what happened, then run it again.",
                "reason": "Open it to see what happened, then run it again.", "at": row.get("last_at")}
    if row.get("review"):
        return {"kind": "review", "reason": row["review"], "at": row.get("review_at")}
    return None


def _add_care(row, job):
    try:
        care = routine_care.snapshot(job)
        if care is None and not is_once(job):
            care = {"enabled": False, "can_undo": False}
        if care is not None:
            row["care"] = {
                key: care[key]
                for key in ("enabled", "tokens", "calls", "budget", "can_undo")
                if key in care
            }
            row["care"].update(
                {
                    key: outcomes.preview(care[key])
                    for key in ("status", "detail")
                    if key in care
                }
            )
    except Exception:
        logger.exception("Could not read routine care")


def _apply_review(conn, row, job, renewed_at, now):
    row["review_at"] = None
    if row["lifetime"] == "once":
        return
    if row["lifetime"] == "review" or renewed_at:
        anchor = (
            renewed_at
            or outcomes.instant(job.get("created_at"))
            or row["last_at"]
            or now
        )
        row["review_at"] = _date_after(anchor, _REVIEW_PERIOD)
    decision = store.item(conn, row["id"], "decision")
    if not decision:
        reason = _review_reason(conn, row, renewed_at, now)
        if reason:
            store.put_item(conn, row["id"], "decision", now, reason)
            decision = store.item(conn, row["id"], "decision")
    if decision and row["state"] not in ("paused", "finished"):
        row["review"] = decision["summary"]
        row["review_at"] = (
            decision["at"] if row["review_at"] is None else row["review_at"]
        )


def _visible(item, row, now) -> bool:
    if item["dismissed"]:
        return False
    kind = item["kind"]
    if row["notify"] == "off":
        return False
    if kind == "decision":
        return row["lifetime"] != "once" and row["notify"] == "changes" and row["state"] not in ("paused", "finished")
    if kind == "failure":
        return True
    if row["notify"] == "failures":
        return False
    period = _BRIEFING_PERIOD if kind == "briefing" else _CHANGE_PERIOD
    return _date_after(item["at"], period) > now


def _items_for(conn, row, now):
    return [
        {
            **{
                key: item[key]
                for key in ("id", "routine_id", "summary", "kind", "at", "session_id")
            },
            "title": row["name"],
        }
        for item in store.items(conn, row["id"])
        if _visible(item, row, now)
    ]


def snapshot(home, jobs, webhooks) -> dict:
    now = outcomes.utc_now()
    rows, items, recency = [], [], {}
    # Decide and publish review signals under the same transaction used by renew and dismiss.
    # Repair runs are part of the routine they repair (its ``repair`` card), not routines of their own.
    jobs = [job for job in jobs if not routine_repair.is_repair_job(job)]
    with store.ledger(home, write=bool(jobs)) as conn:
        for event, inventory in ((False, jobs), (True, webhooks)):
            for job in inventory:
                row = _routine(conn, job, event, now)
                rows.append(row)
                recency[row["id"]] = (
                    row["last_at"] or outcomes.instant(job.get("created_at")) or ""
                )
                items.extend(_items_for(conn, row, now))
    for row, job in zip(rows, jobs):
        _add_care(row, job)
    rows.sort(key=lambda row: (recency[row["id"]], row["id"]), reverse=True)
    # Needs-you rows first (stable: each group keeps its recency order).
    rows.sort(key=lambda row: row.get("needs_you") is None)
    items.sort(key=lambda item: (item["at"], item["id"]), reverse=True)
    return {"routines": rows, "items": items}
