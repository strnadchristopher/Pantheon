"""Self-repair for routines: a failed run starts one investigation at once (see ``routine_repair.md``).

Any failed run of a routine (script exit, timeout, crash, agent error, a refused delivery) starts a
**repair run**: a hidden one-shot agent job (``repair_of`` names the routine) that goes through the
normal scheduler, so it runs on the routine's own profile and model route, under the same budgets,
approvals and session store. The agent gets a dossier with the routine's definition, script source,
the failing output, the last good output and recent history, and ends with a JSON verdict:

* ``fixed``: the routine is run again at once; a green run records the fix quietly in its history.
* ``needs_you``: a plain ask (``cron/routine_asks.py``) tells the person what to do. A routine that
  costs model turns is paused; a script keeps running quietly and the ask clears when it works again.
* ``not_failure``: the exit codes the script uses for "nothing to do" stop counting as failures.

Guardrails: one repair at a time per routine; a failure signature already investigated is not
investigated again until ``retry_after_hours``; daily caps and a turn cap from
``cron.routine_repair``; off globally (``enabled: false``) or per routine (``routine_repair: false``).
State lives in the profile's ``cron/routines.db`` (``routine_repairs``).
"""

from __future__ import annotations

import hashlib
import json
import logging
import re
from datetime import datetime, timedelta
from pathlib import Path

from cron import plain_notice, routine_asks, routine_outcomes as outcomes, routine_store as store

logger = logging.getLogger(__name__)

DEFAULTS = {"enabled": True, "max_turns": 40, "per_day": 8, "per_routine_per_day": 2,
            "retry_after_hours": 24, "notify_fixed": False}
ASK_KEY = "repair"
NEVER_STARTED = "Restart-safe cron worker dispatch failed"
RETRY_SOON_HOURS = 1
ACTIVE = frozenset({"investigating", "verifying"})
_VERDICT = re.compile(r"```json\s*(\{.*?\})\s*```", re.DOTALL)
_EXIT = re.compile(r"^Script exited with code (-?\d+)")
_SCHEMA = "CREATE TABLE IF NOT EXISTS routine_repairs (routine_id TEXT PRIMARY KEY, state TEXT NOT NULL)"
HEADLINES = {
    "investigating": "Pantheon is looking into it",
    "verifying": "Pantheon made a fix and is checking it",
    "fixed": "Fixed by Pantheon",
    "needs_you": "Pantheon needs your help",
    "not_failure": "Not a problem",
    "waiting": "Pantheon will look again later",
}


# -- settings ----------------------------------------------------------------------------------------

def settings() -> dict:
    try:
        from hermes_cli.config import load_config_readonly

        cron = (load_config_readonly() or {}).get("cron")
        raw = cron.get("routine_repair") if isinstance(cron, dict) else None
    except OSError:
        raw = None
    merged = dict(DEFAULTS)
    if isinstance(raw, dict):
        merged.update({key: raw[key] for key in DEFAULTS if key in raw})
    elif raw is False:
        merged["enabled"] = False
    return merged


def enabled_for(job: dict, config: dict | None = None) -> bool:
    if job.get("repair_of") or job.get("routine_repair") is False:
        return False
    return bool((config or settings()).get("enabled"))


def is_repair_job(job: dict) -> bool:
    return bool(job.get("repair_of"))


def owns_failures(job: dict) -> bool:
    """While self-repair watches a routine, its per-run failure ping is withheld: the repair either
    fixes it quietly or raises one plain ask. Repair runs never ping either."""
    try:
        return is_repair_job(job) or enabled_for(job)
    except Exception:  # health: allow BLE001 -- a config read must never swallow a failure notice
        return False


# -- state -------------------------------------------------------------------------------------------

def _read(conn, routine_id: str) -> dict:
    if conn is None or not conn.execute(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='routine_repairs'").fetchone():
        return {}
    row = conn.execute("SELECT state FROM routine_repairs WHERE routine_id=?", (routine_id,)).fetchone()
    try:
        return json.loads(row["state"]) if row else {}
    except ValueError:
        return {}


def _write(conn, routine_id: str, state: dict) -> None:
    conn.execute(_SCHEMA)
    conn.execute("INSERT INTO routine_repairs VALUES (?, ?) ON CONFLICT (routine_id) DO UPDATE SET state=excluded.state",
                 (routine_id, json.dumps(state)))


def _repairs_today(conn, day: str) -> int:
    if not conn.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='routine_repairs'").fetchone():
        return 0
    total = 0
    for row in conn.execute("SELECT state FROM routine_repairs"):
        try:
            attempts = json.loads(row["state"]).get("attempts") or {}
        except ValueError:
            continue
        total += attempts.get("count", 0) if attempts.get("day") == day else 0
    return total


def _event(conn, routine_id: str, state: dict, status: str, text: str, *, session_id: str | None = None) -> None:
    """Set the status and add one plain line to the routine's history (``routine_outcomes``)."""
    now = outcomes.utc_now()
    state.update(status=status, at=now)
    conn.execute(
        "INSERT OR IGNORE INTO routine_outcomes VALUES (?, ?, ?, ?, ?, ?, ?, 1)",
        (routine_id, f"repair:{now}:{status}", now, f"repair_{status}", text,
         hashlib.sha256(text.encode()).hexdigest(), session_id),
    )


def snapshot(conn, job: dict) -> dict:
    """The routine's repair card for the Routines view (plain words only)."""
    state = _read(conn, job["id"])
    status = state.get("status")
    card = {"enabled": enabled_for(job), "status": status, "headline": HEADLINES.get(status),
            "at": state.get("at"), "cause": state.get("cause"), "changed": state.get("changed"),
            "session_id": state.get("session_id")}
    if status == "waiting":
        card["detail"] = state.get("detail")
    return {key: value for key, value in card.items() if value is not None or key == "enabled"}


# -- failure path ------------------------------------------------------------------------------------

def signature(job: dict, kind: str, text: str) -> str:
    normalized = re.sub(r"\d+", "#", " ".join(str(text or "").lower().split()))[:300]
    return hashlib.sha256(f"{job['id']}|{kind}|{normalized}".encode()).hexdigest()[:16]


def failure_kind(job: dict, error: str, delivery_error: str | None) -> str:
    if delivery_error and not error:
        return "delivery"
    lowered = error.lower()
    if "timed out" in lowered or "timeout" in lowered:
        return "timeout"
    return "script" if job.get("no_agent") else "agent"


def quiet_exit(job: dict, output: str | None) -> bool:
    """A script exit the routine's repair marked as "nothing to do" rather than a fault."""
    codes = job.get("quiet_exit_codes")
    match = _EXIT.match(str(output or ""))
    return bool(codes and match and int(match.group(1)) in codes)


def observe(job: dict, *, success: bool, error: str | None, delivery_error: str | None,
            execution_id: str, response: str | None = None, session_id: str | None = None) -> None:
    """Bookkeeping hook for every finished run (never raises)."""
    try:
        if is_repair_job(job):
            finish(job, success=success, response=response, error=error, session_id=session_id)
            return
        config = settings()
        if not enabled_for(job, config):
            return
        from hermes_constants import get_hermes_home

        home = get_hermes_home()
        if success and not delivery_error:
            _green(home, job, config)
            return
        if _skip_failure(job, error):
            return
        text = str(error or "") or f"Delivery: {delivery_error}"
        _failed(home, job, config, failure_kind(job, str(error or ""), delivery_error), text, execution_id)
    except Exception:  # health: allow BLE001 -- repair bookkeeping never breaks the run's own bookkeeping
        logger.warning("Routine repair could not observe a run of %s", job.get("id"), exc_info=True)


def never_started(error: str | None) -> bool:
    """Whether the run's worker died before it took the job, so nothing of the routine ran."""
    return str(error or "").startswith(NEVER_STARTED)


def retries_soon(job: dict) -> bool:
    """A first run that never started, with the next one due soon: the schedule fixes it. A second in a
    row, or a long wait for the next run, is a failure like any other."""
    due = outcomes.instant(job.get("next_run_at"))
    return (never_started(job.get("last_error")) and int(job.get("failure_streak") or 0) < 2
            and _within(outcomes.utc_now(), due, RETRY_SOON_HOURS))


def _skip_failure(job: dict, error: str | None) -> bool:
    from cron import routine_usage
    from cron.quota_hold import hold_active
    from cron.unreachable_retry import is_retry_run

    if routine_usage.is_admission_error(error) or "[blocked_config" in str(error or ""):
        return True  # refused before running: budgets and config checks say so themselves
    if str(error or "").endswith(": runtime_draining"):
        return True  # a restarting gateway admitted nothing: the routine is not broken, the next fire runs
    from cron.jobs import get_job

    current = get_job(job["id"])
    if current is None or current.get("state") in ("paused", "completed") or current.get("paused_at"):
        return True  # it stopped itself (or was stopped): nothing will run to repair
    if retries_soon(current):
        return True
    return bool(job.get("_model_unreachable") or job.get("_session_storage_busy") or hold_active(job)
                or is_retry_run(job))


def _green(home: Path, job: dict, config: dict) -> None:
    routine_asks.clear(home, job["id"], source="repair")
    with store.ledger(home, write=True) as conn:
        state = _read(conn, job["id"])
        if state.get("status") == "verifying":
            text = "Fixed by Pantheon. " + " ".join(filter(None, (state.get("cause"), state.get("changed"))))
            _event(conn, job["id"], state, "fixed", text.strip(), session_id=state.get("session_id"))
            if config.get("notify_fixed"):
                store.put_item(conn, job["id"], "change", state["at"], text.strip(), session_id=state.get("session_id"))
            _write(conn, job["id"], state)
        elif state.get("status") in ("needs_you", "waiting"):
            _event(conn, job["id"], state, "recovered", "Working again.")
            _write(conn, job["id"], state)


def _failed(home: Path, job: dict, config: dict, kind: str, text: str, execution_id: str) -> None:
    sig = signature(job, kind, text)
    now = outcomes.utc_now()
    with store.ledger(home, write=True) as conn:
        state = _read(conn, job["id"])
        decision = _decide(conn, job, state, config, sig, now)
        if decision == "verify_failed":
            # The fix did not hold: stop investigating and ask, once.
            _needs_you(conn, home, job, state, verdict=state.get("verdict") or {},
                       lead="Pantheon tried a fix but it didn't hold.")
        elif decision == "start":
            day = now[:10]
            attempts = state.get("attempts") or {}
            count = attempts.get("count", 0) if attempts.get("day") == day else 0
            state.update(signature=sig, attempts={"day": day, "count": count + 1}, failed_execution=execution_id,
                         cause=None, changed=None, verdict=None, session_id=None, repair_job_id=None)
            _event(conn, job["id"], state, "investigating", "Pantheon is looking into why this stopped working.")
        elif decision == "wait":
            state.update(signature=sig, detail="Today's repair limit is used up. It will look again tomorrow.")
            _event(conn, job["id"], state, "waiting", "Pantheon will look into this tomorrow.")
        if decision is None:
            return
        pause = state.pop("pause", None)
        _write(conn, job["id"], state)
    _pause_if_asked(job["id"], {"pause": pause})
    if decision != "start":
        return
    try:
        repair_id = _start(home, job, config, kind, text)
    except Exception:  # health: allow BLE001 -- the routine must still say it needs a hand
        logger.warning("Could not start a repair run for %s", job["id"], exc_info=True)
        repair_id = None
    with store.ledger(home, write=True) as conn:
        state = _read(conn, job["id"])
        if repair_id is None:
            _needs_you(conn, home, job, state, verdict={}, lead=None)
        else:
            state["repair_job_id"] = repair_id
        pause = state.pop("pause", None)
        _write(conn, job["id"], state)
    _pause_if_asked(job["id"], {"pause": pause})


def _decide(conn, job: dict, state: dict, config: dict, sig: str, now: str) -> str | None:
    """``start`` a repair, ``verify_failed``, ``wait`` (daily cap), or None (nothing to do)."""
    from cron.jobs import get_job

    status = state.get("status")
    if status == "investigating":
        repair = get_job(state.get("repair_job_id") or "")
        if repair is not None and repair.get("state") != "completed":
            return None  # one repair at a time
        if repair is None and _within(state.get("at"), now, 1):
            return None  # the repair run is being created
    if status == "verifying":
        return "verify_failed"
    recent = _within(state.get("at"), now, float(config.get("retry_after_hours") or 0))
    if state.get("signature") == sig and status in ("needs_you", "not_failure", "fixed", "waiting") and recent:
        return None  # this failure was already investigated: back off
    day = now[:10]
    attempts = state.get("attempts") or {}
    count = attempts.get("count", 0) if attempts.get("day") == day else 0
    if count >= int(config.get("per_routine_per_day") or 0) or \
            _repairs_today(conn, day) >= int(config.get("per_day") or 0):
        return "wait" if status != "waiting" or state.get("signature") != sig else None
    return "start"


def _pause_if_asked(routine_id: str, state: dict) -> None:
    if state.pop("pause", None):
        from cron.jobs import pause_job

        pause_job(routine_id, reason="Paused until you sort out what Pantheon asked for.")


def _within(at: str | None, now: str, hours: float) -> bool:
    try:
        return bool(at) and datetime.fromisoformat(now) - datetime.fromisoformat(at) < timedelta(hours=hours)
    except (TypeError, ValueError):
        return False


# -- the repair run ----------------------------------------------------------------------------------

def _title(job: dict) -> str:
    from cron.routine_titles import title_for

    return title_for(job)


def _start(home: Path, job: dict, config: dict, kind: str, text: str) -> str:
    from cron import jobs as cron_jobs
    from cron.routine_repair_brief import dossier, prompt

    path = dossier(home, job, kind, text)
    repair = cron_jobs.create_job(
        prompt=prompt(job, path, int(config.get("max_turns") or 40)), schedule="1m",
        name=f"Repair: {_title(job)}"[:80], deliver="local", repeat=1,
        model=job.get("model"), provider=job.get("provider"), base_url=job.get("base_url"),
        workdir=job.get("workdir") or None, routine_notify="off",
    )
    cron_jobs.update_job(repair["id"], {"repair_of": job["id"], "max_turns": int(config.get("max_turns") or 40),
                                        "next_run_at": outcomes.utc_now()})
    logger.info("Routine %s failed (%s); repair run %s queued", job["id"], kind, repair["id"])
    return repair["id"]


def parse_verdict(response: str | None) -> dict:
    blocks = _VERDICT.findall(str(response or ""))
    for block in reversed(blocks):
        try:
            verdict = json.loads(block)
        except ValueError:
            continue
        if isinstance(verdict, dict) and verdict.get("outcome") in ("fixed", "needs_you", "not_failure"):
            return verdict
    return {}


def _sentence(value, limit: int = 300) -> str | None:
    text = " ".join(str(value or "").split())[:limit]
    return text or None


def finish(job: dict, *, success: bool, response: str | None, error: str | None, session_id: str | None) -> None:
    from cron.jobs import get_job, trigger_job, update_job
    from hermes_constants import get_hermes_home

    home = get_hermes_home()
    routine = get_job(job["repair_of"])
    if routine is None:
        return
    verdict = parse_verdict(response) if success else {}
    outcome = verdict.get("outcome")
    run_again = False
    with store.ledger(home, write=True) as conn:
        state = _read(conn, routine["id"])
        if state.get("repair_job_id") != job["id"]:
            return
        state.update(cause=_sentence(verdict.get("cause")), changed=_sentence(verdict.get("changed")),
                     verdict=verdict, session_id=session_id)
        if outcome == "fixed" and verdict.get("verified") is not False:
            _event(conn, routine["id"], state, "verifying",
                   "Pantheon made a fix and is running it again to check.", session_id=session_id)
            run_again = True
        elif outcome == "not_failure":
            codes = [code for code in verdict.get("quiet_exit_codes") or [] if type(code) is int and code != 0]
            if codes:
                update_job(routine["id"], {"quiet_exit_codes": sorted(set(codes) | set(routine.get("quiet_exit_codes") or []))})
            _event(conn, routine["id"], state, "not_failure",
                   "Not a problem: " + (state.get("cause") or "this is how the routine reports nothing to do."),
                   session_id=session_id)
            routine_asks.clear_in(conn, routine["id"], source="repair")
        else:
            _needs_you(conn, home, routine, state, verdict=verdict, lead=None)
        pause = state.pop("pause", None)
        _write(conn, routine["id"], state)
    _pause_if_asked(routine["id"], {"pause": pause})
    if run_again:
        trigger_job(routine["id"])


def _needs_you(conn, home: Path, routine: dict, state: dict, *, verdict: dict, lead: str | None) -> None:
    title = _title(routine)
    subject, body, _plain = plain_notice.ensure(verdict.get("subject"), verdict.get("body"), title=title)
    if lead and not verdict.get("subject"):
        subject, body = f"“{title}” needs a hand", f"{lead} Open it to see what was tried."
        subject, body, _plain = plain_notice.ensure(subject, body, title=title)
    costly = not routine.get("no_agent")
    if costly and routine.get("state") != "paused":
        state["pause"] = True  # the caller pauses it once the ledger write is done
    note = ("Paused until this is sorted, so it stops spending model time." if costly
            else "It keeps checking quietly and clears this when it works again.")
    _event(conn, routine["id"], state, "needs_you", f"Asked you: {subject}", session_id=state.get("session_id"))
    asks = [{"key": ASK_KEY, "subject": subject, "body": body,
             "actions": routine_asks.clean_actions(verdict.get("actions"))}]
    routine_asks.upsert(conn, routine["id"], asks, source="repair", note=note)


# -- operator actions --------------------------------------------------------------------------------

def act(home: Path, job: dict, value: str) -> None:
    """``on``/``off`` for this routine, or ``now``: investigate its latest failure right away."""
    from cron.jobs import update_job

    if value in ("on", "off"):
        update_job(job["id"], {"routine_repair": value == "on"})
        return
    if value != "now":
        raise ValueError("Self-repair must be on, off or now.")
    if job.get("routine_repair") is False:
        raise ValueError("Self-repair is off for this routine. Turn it on first.")
    with store.ledger(home, write=True) as conn:
        state = _read(conn, job["id"])
        if state.get("status") in ACTIVE:
            raise ValueError("Pantheon is already looking into this routine.")
        state.update(signature=None, attempts={})  # a person asked: skip the back-off and the routine's cap
        _write(conn, job["id"], state)
    error = str(job.get("last_error") or "The routine was asked to be checked.")
    _failed(home, job, dict(settings(), per_day=10**6), failure_kind(job, error, None), error, "manual")
