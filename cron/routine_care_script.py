"""Evidence and runtime guards for restoring a previously successful script deadline."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
from uuid import uuid4

from cron import routine_usage as usage
from cron.job_definition import JOB_DEFINITION_FIELDS
from cron.jobs import is_job_runnable
from cron.quota_hold import hold_active, is_recovery_fire
from cron.unreachable_retry import is_retry_run

_MAX_SCRIPT_BYTES = 1024 * 1024
_MAX_TIMEOUT_SECONDS = 120
_ACTIVE = frozenset({"verifying", "repaired"})


def _fingerprint(job: dict, path: Path) -> str | None:
    if not job.get("no_agent") or not job.get("script"):
        return None
    fields = {key: job.get(key) for key in JOB_DEFINITION_FIELDS | {"interpreter", "created_at"}}
    try:
        with path.open("rb") as stream:
            contents = stream.read(_MAX_SCRIPT_BYTES + 1)
        if len(contents) > _MAX_SCRIPT_BYTES:
            return None
        fingerprint = hashlib.sha256(contents)
        fingerprint.update(json.dumps([str(path), fields], sort_keys=True).encode())
        return fingerprint.hexdigest()
    except (OSError, TypeError, ValueError):
        return None


def still_matches(job: dict, repair: dict) -> bool:
    from cron.scheduler import _fire_secret_scope
    from cron.scheduler_provider import routed_profile_fire
    from cron.scheduler_script import _get_script_timeout, _resolve_script_path

    if not job.get("no_agent") or not job.get("script"):
        return False
    path, _ = _resolve_script_path(job["script"])
    if path is None or _fingerprint(job, path) != repair["fingerprint"]:
        return False
    if routed_profile_fire():
        with _fire_secret_scope():
            return _get_script_timeout() == repair["diff"]["before_seconds"]
    return _get_script_timeout() == repair["diff"]["before_seconds"]


def track_script(job: dict) -> bool:
    if not (job.get("no_agent") and job.get("execution_id") and job.get("_scheduled_instant")):
        return False
    if (not usage.store_path().is_file() or is_retry_run(job) or hold_active(job)
            or is_recovery_fire(job, job["_scheduled_instant"])):
        return False
    with usage.store() as conn:
        return bool(usage.read_state(conn, job["id"]).get("enabled"))


def start_script(job: dict, path: Path, timeout: int) -> int:
    """Reserve the next normal run as a single verification attempt before spawning."""
    from cron.routine_care import _event

    signature = _fingerprint(job, path)
    with usage.store(write=True) as conn:
        state = usage.read_state(conn, job["id"])
        if not state.get("enabled"):
            return timeout
        if state.get("status") in _ACTIVE:
            repair = state["repair"]
            if (signature != repair["fingerprint"] or timeout != repair["diff"]["before_seconds"]
                    or state.get("trial")):
                state.pop("trial", None)
                _event(state, "rolled_back", "The timeout override was removed after settings changed or verification was interrupted.")
            else:
                timeout = repair["diff"]["after_seconds"]
                if state["status"] == "verifying":
                    state["trial"] = job["execution_id"]
        state["observation"] = dict(id=job["execution_id"], fingerprint=signature, timeout=timeout)
        usage.write_state(conn, job["id"], state)
    return timeout


def record_script(job: dict, *, outcome: str, elapsed: float) -> None:
    with usage.store(write=True) as conn:
        state = usage.read_state(conn, job["id"])
        observation = state.get("observation")
        if state.get("enabled") and observation and observation["id"] == job["execution_id"]:
            observation.update(outcome=outcome, elapsed=elapsed)
            usage.write_state(conn, job["id"], state)


def observe_completion(state: dict, execution_id: str, success: bool, current: dict, event) -> None:
    observation = state.get("observation")
    if observation and observation["id"] == execution_id:
        state.pop("observation")
    else:
        observation = {}
    if state.get("trial") == execution_id:
        state.pop("trial")
        if state.get("status") == "verifying":
            if success and observation.get("outcome") == "success":
                event(state, "repaired", "The next scheduled run succeeded with the adjusted script timeout.", execution_id)
            else:
                event(state, "rolled_back", "Verification failed. The timeout override was removed; review the run history.",
                      execution_id)
        return

    if success and state.get("status") == "decision" and not state.get("attempted"):
        event(state, "watching", "The routine recovered on its own.", execution_id)
    if state.get("status") in {"decision", "undone", "rolled_back", "off", "repaired"}:
        return
    if state.get("status") in {"queued", "checking"}:
        event(state, "decision", "A new scheduled run superseded the repair check. Review the run history.", execution_id)
        return
    if success:
        state.pop("failure", None)
        if observation.get("fingerprint") and observation.get("outcome") == "success":
            state["good"] = observation
        else:
            state.pop("good", None)
        return
    _consider_repair(state, observation, current, execution_id, event)


def _consider_repair(state: dict, observation: dict, current: dict, execution_id: str, event) -> None:
    signature = observation.get("fingerprint")
    if observation.get("outcome") != "timeout" or not signature:
        state.pop("failure", None)
    else:
        timeout = observation["timeout"]
        previous = state.get("failure", {})
        same = (previous.get("fingerprint"), previous.get("timeout")) == (signature, timeout)
        state["failure"] = dict(fingerprint=signature, timeout=timeout, count=previous["count"] + 1 if same else 1)
        if state["failure"]["count"] < 2:
            return
        good = state.get("good", {})
        # Restore a proven deadline, or allow one bounded trial for a script that
        # has grown slower without a settings change. Never replay a failed fire.
        target = None
        if signature == good.get("fingerprint"):
            if timeout <= good["elapsed"] < good["timeout"] <= _MAX_TIMEOUT_SECONDS:
                target = good["timeout"]
            elif timeout == good["timeout"] and timeout < _MAX_TIMEOUT_SECONDS:
                target = min(2 * timeout, _MAX_TIMEOUT_SECONDS)
        if target and not state.get("attempted") and is_job_runnable(current):
            state["ticket"] = "repair:" + uuid4().hex
            state["repair"] = dict(fingerprint=signature, last_run_at=current.get("last_run_at"),
                                   diff={"before_seconds": timeout, "after_seconds": target})
            event(state, "queued", "Two scheduled runs timed out. A repair check is queued.",
                  execution_id)
            return
    if current.get("failure_streak", 0) >= 2 and is_job_runnable(current):
        event(state, "decision", "Review the recurring script failure and timeout in the run history.", execution_id)
