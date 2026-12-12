"""Opt-in care for recurring cron jobs. All state is local to the bound profile."""

from __future__ import annotations

import contextvars
import logging
import re
import sqlite3
import threading
import time
from datetime import datetime, timedelta
from pathlib import Path
from uuid import uuid4

from cron import routine_usage as usage
from cron.constants import is_recurring
from cron.executions import get_execution, latest_execution
from cron.jobs import get_job, is_job_runnable

logger = logging.getLogger(__name__)

_DEADLINE_SECONDS = 30
_RESTORE = "restore_timeout"
_ACTIVE = frozenset({"verifying", "repaired"})
_END = frozenset({"decision", "rolled_back", "undone"})
_WORKERS = threading.BoundedSemaphore(4)
_ACTIVE_HOMES: set[Path] = set()
_WORKER_LOCK = threading.Lock()
_STORE_ERRORS = (OSError, sqlite3.Error, ValueError)


def _event(state: dict, status: str, detail: str, execution_id: str | None = None) -> None:
    state.update(status=status, detail=detail)
    audit: dict = dict(at=usage.utc_now().isoformat(), status=status, detail=detail)
    if execution_id:
        audit["execution_id"] = execution_id
    if state.get("repair"):
        audit["diff"] = dict(state["repair"]["diff"])
    state["audit"] = [*state.get("audit", [])[-19:], audit]


def snapshot(job: dict) -> dict | None:
    """Project stored care and current UTC-month meter into the dashboard wire shape."""
    if not usage.store_path().is_file():
        return None
    with usage.store() as conn:
        state = usage.read_state(conn, job["id"])
        measured = usage.month_usage(conn, job["id"])
    if not state and measured["calls"] is None and measured["tokens"] is None and not measured["calls_partial"]:
        return None
    info: dict = dict(enabled=bool(state.get("enabled")), can_undo=False)
    for key in ("tokens", "calls"):
        if measured[key] is not None:
            info[key] = measured[key]
    if state.get("budget"):
        info["budget"] = state["budget"]
    for key in ("status", "detail"):
        if state.get(key):
            info[key] = state[key]
    if state.get("status") in _ACTIVE:
        from cron.routine_care_script import still_matches

        info["can_undo"] = still_matches(job, state["repair"])
    if reason := usage.budget_reason(state, measured):
        info.update(status="budget_reached", detail=reason)
    gaps = [key for key in ("tokens", "calls") if measured[f"{key}_partial"]]
    if gaps:
        note = f"Monthly usage is incomplete ({' and '.join(gaps)} unavailable for some starts)."
        info["detail"] = " ".join(filter(None, (info.get("detail"), note)))
    return info


def act(job: dict, action: str, value: str) -> None:
    """Apply one validated operator action inside the owning profile."""
    job_id = job["id"]
    current = get_job(job_id)
    if current is None:
        raise ValueError("This routine is no longer in the active profile.")
    if action == "care" and value not in ("on", "off"):
        raise ValueError("Care must be on or off.")
    if action == "care" and value == "on" and not is_recurring(current):
        raise ValueError("Automatic care is available for recurring cron routines.")
    if action == "budget" and (
        not isinstance(value, str) or not re.fullmatch(r"[0-9]{1,19}", value) or int(value) >= 2**63
    ):
        raise ValueError("Budget must be a whole monthly token limit, or 0 to remove it.")
    if action not in {"care", "budget", "undo"}:
        raise ValueError("Unknown routine care action.")
    if action == "budget" and int(value):
        if not is_recurring(current) or (current.get("repeat") or {}).get("times"):
            raise ValueError("Monthly budgets require a recurring routine without a run limit.")
        _budget_guard(job_id, True)
    with usage.store(write=True) as conn:
        state = usage.read_state(conn, job_id)
        if action == "budget":
            state["budget"] = int(value)
        elif action == "undo":
            from cron.routine_care_script import still_matches

            if state.get("status") not in _ACTIVE or not still_matches(current, state["repair"]):
                raise ValueError("The repair is no longer active or the script settings changed.")
            _event(state, "undone", "Automatic timeout restoration was undone.")
        elif (value == "on") != bool(state.get("enabled")):
            state["enabled"] = value == "on"
            for field in ("good", "failure", "ticket", "observation", "trial"):
                state.pop(field, None)
            if value == "off":
                _event(state, "off", "Automatic care is off. Any timeout override has been removed.")
            elif state.get("attempted"):
                _event(state, "decision", "Automatic care already used its repair attempt. Review the routine settings.")
            else:
                _event(state, "watching", "Care is observing scheduled runs.")
        usage.write_state(conn, job_id, state)
    if action == "budget" and not int(value):
        _budget_guard(job_id, False)


def _budget_guard(job_id: str, enabled: bool) -> None:
    from cron.jobs import update_job

    if not update_job(job_id, {"routine_budget_guard": enabled}):
        raise ValueError("Routine no longer exists.")


def completed(job: dict, execution_id: str, success: bool, error: str | None) -> None:
    """Observe a fenced terminal occurrence. No model call runs in the completion path."""
    if not success and usage.is_admission_error(error):
        return
    try:
        _completed(job, execution_id, success)
    except _STORE_ERRORS:
        logger.warning("Could not record routine care completion", exc_info=True)


def _completed(job: dict, execution_id: str, success: bool) -> None:
    if not usage.store_path().is_file() or not is_recurring(job):
        return
    job_id = job["id"]
    with usage.store() as conn:
        if not usage.read_state(conn, job_id).get("enabled"):
            return
    record = get_execution(execution_id)
    if (not record or record["job_id"] != job_id or not record["scheduled_instant"]
            or record["status"] != ("completed" if success else "failed")):
        return
    latest = latest_execution(job_id)
    if latest and latest["id"] != execution_id:
        return
    current = get_job(job_id)
    if current is None:
        return

    from cron.quota_hold import hold_active
    from cron.routine_care_script import observe_completion
    from cron.unreachable_retry import is_retry_run

    with usage.store(write=True) as conn:
        state = usage.read_state(conn, job_id)
        previous = state.get("since")
        if not state.get("enabled") or (previous and
                datetime.fromisoformat(record["claimed_at"]) <= datetime.fromisoformat(previous)):
            return
        state["since"] = record["claimed_at"]
        # A newer failure/success may supersede this callback. The script evidence is also
        # execution-scoped, so manual runs and retries cannot validate a repair.
        if not success and (current.get("unreachable_retry") or hold_active(current) or is_retry_run(job)):
            state.pop("failure", None)
        elif job.get("no_agent"):
            observe_completion(state, execution_id, success, current, _event)
        elif success and state.get("status") == "decision" and not state.get("attempted"):
            _event(state, "watching", "The routine recovered on its own.", execution_id)
        elif (not success and is_job_runnable(current) and current.get("failure_streak", 0) >= 2
              and state.get("status") not in _END):
            _event(state, "decision", "Review the run history and fix the recurring failure in the routine settings.",
                   execution_id)
        usage.write_state(conn, job_id, state)


def _diagnose(diff: dict, observed: dict, can_start) -> tuple[object, bool]:
    from agent.auxiliary_client import (
        AuxiliaryExplicitCancellation, _resolve_task_provider_model, _run_protected_sync_provider_call,
        aux_interrupt_protection, auxiliary_max_tokens_param, resolve_provider_client,
    )

    before, after = diff["before_seconds"], diff["after_seconds"]
    deadline = time.monotonic() + 15
    task = "routine_care"
    provider, requested_model, base_url, api_key, api_mode = _resolve_task_provider_model(task)
    if provider.strip().lower() == "auto":
        return None, False
    client, model = resolve_provider_client(provider, model=requested_model, explicit_base_url=base_url,
                                            explicit_api_key=api_key, api_mode=api_mode, task=task)
    if client is None or not model:
        return None, False

    def create(request: dict):
        if time.monotonic() >= deadline or not can_start():
            raise AuxiliaryExplicitCancellation()
        observed["dispatched"] = True
        return client.chat.completions.create(**request)

    with aux_interrupt_protection(cancel_check=lambda: time.monotonic() >= deadline):
        response = _run_protected_sync_provider_call(create, {
            "model": model, "timeout": 12, **auxiliary_max_tokens_param(24, model=model),
            "messages": [
                {"role": "system", "content": "Reply with exactly restore_timeout or review. "
                 "Approve a bounded timeout trial only for a previously successful, unchanged script."},
                {"role": "user", "content": f"Previously successful unchanged script timed out twice at {before}s. "
                 f"Try {after}s at the next scheduled run with rollback on failure?"},
            ],
        })
    # Only the enum is actionable. Provider output never becomes durable text or runtime input.
    choices = getattr(response, "choices", None) or ()
    content = getattr(getattr(choices[0], "message", None), "content", None) if choices else None
    return getattr(response, "usage", None), isinstance(content, str) and content.strip() == _RESTORE


def _claim_diagnosis() -> tuple[str, dict] | None:
    now = usage.utc_now()
    with usage.store(write=True) as conn:
        rows = conn.execute("SELECT job_id, state FROM care WHERE json_extract(state, '$.status') IN ('queued','checking')")
        for row in rows.fetchall():
            job_id, state = row["job_id"], usage.read_state(conn, row["job_id"])
            if state["status"] == "checking":
                if now >= datetime.fromisoformat(state["deadline"]):
                    _event(state, "decision", "The repair check expired. Review the script timeout in the routine history.")
                    usage.write_state(conn, job_id, state)
                continue
            ticket = state["ticket"]
            if reason := usage.reserve(conn, job_id, ticket, state):
                _event(state, "decision", reason)
                usage.write_state(conn, job_id, state)
                continue
            state["attempted"] = True
            state["deadline"] = (now + timedelta(seconds=_DEADLINE_SECONDS)).isoformat()
            _event(state, "checking", "Checking a bounded script timeout adjustment.")
            usage.write_state(conn, job_id, state)
            return job_id, state
    return None


def _finish_diagnosis(job_id: str, claimed: dict, approved: bool) -> None:
    from cron.routine_care_script import still_matches

    current = get_job(job_id)
    with usage.store(write=True) as conn:
        state = usage.read_state(conn, job_id)
        if state.get("ticket") != claimed["ticket"] or state.get("status") != "checking":
            return
        if (approved and usage.utc_now() < datetime.fromisoformat(state["deadline"])
                and current is not None and is_job_runnable(current)
                and not current.get("fire_claim") and not current.get("unreachable_retry")
                and current.get("last_run_at") == state["repair"]["last_run_at"]
                and still_matches(current, state["repair"])):
            _event(state, "verifying", "Adjusted the script timeout for the next scheduled run.")
        else:
            _event(state, "decision", "Review the script and its timeout in the routine history before making a change.")
        usage.write_state(conn, job_id, state)


def _release_worker(home: Path) -> None:
    with _WORKER_LOCK:
        _ACTIVE_HOMES.remove(home)
        _WORKERS.release()


def _work(home: Path) -> None:
    try:
        from agent.runtime_scope import bind_profile_scope

        with bind_profile_scope(home.parent.parent):
            claimed = _claim_diagnosis()
            if claimed is not None:
                _run_diagnosis(*claimed)
    except Exception:  # health: allow BLE001 -- profile auth/config setup is an off-turn best-effort operation
        logger.warning("Could not process routine care check", exc_info=True)
    finally:
        _release_worker(home)


def _run_diagnosis(job_id: str, state: dict) -> None:
    from agent.auxiliary_client import AuxiliaryExplicitCancellation
    from cron.routine_care_script import still_matches

    reported = None
    approved = False
    observed: dict = {}
    current = get_job(job_id)
    try:
        if (current and is_job_runnable(current) and not current.get("fire_claim")
                and current.get("last_run_at") == state["repair"]["last_run_at"]
                and still_matches(current, state["repair"]) and _diagnosis_current(job_id, state)):
            reported, approved = _diagnose(state["repair"]["diff"], observed,
                                           lambda: _diagnosis_current(job_id, state))
    except (Exception, AuxiliaryExplicitCancellation):  # health: allow BLE001 -- provider/config failures become an operator decision
        logger.debug("Routine care diagnosis did not return a result")
    try:
        calls = int("dispatched" in observed)
        total = getattr(reported, "total_tokens", None)
        if total is None and reported is not None:
            prompt, completion = getattr(reported, "prompt_tokens", None), getattr(reported, "completion_tokens", None)
            if type(prompt) is int and type(completion) is int:
                total = prompt + completion
        usage.settle(state["ticket"], tokens=(total or None) if calls else 0, calls=calls)
    finally:
        _finish_diagnosis(job_id, state, approved)


def _diagnosis_current(job_id: str, claimed: dict) -> bool:
    with usage.store() as conn:
        state = usage.read_state(conn, job_id)
        return (state.get("status") == "checking" and state.get("ticket") == claimed["ticket"]
                and usage.utc_now() < datetime.fromisoformat(state["deadline"])
                and not usage.budget_reason(state, usage.month_usage(conn, job_id)))


def dispatch_pending() -> None:
    """Borrow a bounded daemon worker from the owning gateway tick."""
    try:
        if not usage.store_path().is_file():
            return
        with usage.store() as conn:
            queued = conn.execute(
                "SELECT 1 FROM care WHERE json_extract(state, '$.status') IN ('queued','checking') LIMIT 1"
            ).fetchone()
        if not queued:
            return
        home = usage.store_path()
        with _WORKER_LOCK:
            if home in _ACTIVE_HOMES or not _WORKERS.acquire(blocking=False):
                return
            _ACTIVE_HOMES.add(home)
        try:
            threading.Thread(target=contextvars.copy_context().run, args=(_work, home),
                             name="cron-routine-care", daemon=True).start()
        except RuntimeError:
            _release_worker(home)
            raise
    except (*_STORE_ERRORS, RuntimeError):
        logger.warning("Could not dispatch routine care check", exc_info=True)
