"""Profile-local storage and measured model usage for cron routines."""

from __future__ import annotations

import json
import logging
import sqlite3
from contextlib import contextmanager
from datetime import UTC, datetime, timedelta
from pathlib import Path
from uuid import uuid4

from cron.jobs import _ensure_cron_dir, _secure_dir
from hermes_cli.sqlite_util import open_db, transaction
from hermes_constants import get_hermes_home

logger = logging.getLogger(__name__)
_BUDGET_REACHED = "Routine monthly token budget reached"
_METER_UNAVAILABLE = "Routine model start blocked because its usage ledger is unavailable. Check the profile's cron storage."
_ALREADY_REGISTERED = "Model usage for this routine execution is already registered."


def store_path() -> Path:
    return get_hermes_home().resolve() / "cron" / "routine_care.db"


def _schema(conn: sqlite3.Connection) -> None:
    conn.execute("""CREATE TABLE IF NOT EXISTS care (
        job_id TEXT PRIMARY KEY, state TEXT NOT NULL
    )""")
    conn.execute("""CREATE TABLE IF NOT EXISTS usage (
        id TEXT PRIMARY KEY, job_id TEXT NOT NULL, month TEXT NOT NULL,
        tokens INTEGER, calls INTEGER
    )""")
    conn.execute("CREATE INDEX IF NOT EXISTS routine_usage_month ON usage(month, job_id)")


@contextmanager
def store(*, write: bool = False):
    path = store_path()
    if not path.is_file():
        _ensure_cron_dir(path.parent)
        _secure_dir(path.parent)
    conn = open_db(path, db_label="cron/routine_care.db", busy_timeout_ms=500,
                   synchronous_full=True, initialize=_schema)
    with transaction(conn, immediate=write):
        yield conn


def read_state(conn: sqlite3.Connection, job_id: str) -> dict:
    row = conn.execute("SELECT state FROM care WHERE job_id=?", (job_id,)).fetchone()
    return json.loads(row["state"]) if row else {}


def write_state(conn: sqlite3.Connection, job_id: str, state: dict) -> None:
    conn.execute(
        "INSERT INTO care VALUES (?, ?) ON CONFLICT(job_id) DO UPDATE SET state=excluded.state",
        (job_id, json.dumps(state)),
    )


def utc_now() -> datetime:
    return datetime.now(UTC)


def month_usage(conn: sqlite3.Connection, job_id: str) -> dict:
    row = conn.execute(
        """SELECT SUM(tokens) AS tokens, SUM(calls) AS calls,
                  COUNT(tokens) < COUNT(*) AS tokens_partial,
                  COUNT(calls) < COUNT(*) AS calls_partial
           FROM usage WHERE month=? AND job_id=?""",
        (utc_now().strftime("%Y-%m"), job_id),
    ).fetchone()
    return dict(row)


def budget_reason(state: dict, usage: dict) -> str | None:
    budget = state.get("budget")
    if budget and usage["tokens"] is not None and usage["tokens"] >= budget:
        return (
            f"{_BUDGET_REACHED} ({usage['tokens']:,}/{budget:,} measured tokens). "
            "Increase or remove the budget, or wait for the next UTC month."
        )
    return None


def reserve(conn: sqlite3.Connection, job_id: str, usage_id: str, state: dict) -> str | None:
    """Check and stamp a start atomically. A crash leaves the usage unknown."""
    if state.get("budget"):
        reason = budget_reason(state, month_usage(conn, job_id))
        if reason:
            return reason
    now = utc_now()
    conn.execute("DELETE FROM usage WHERE month < ?",
                 ((now.replace(day=1) - timedelta(days=1)).strftime("%Y-%m"),))
    inserted = conn.execute("INSERT OR IGNORE INTO usage(id, job_id, month) VALUES (?, ?, ?)",
                            (usage_id, job_id, now.strftime("%Y-%m")))
    if not inserted.rowcount:
        return _ALREADY_REGISTERED
    return None


def _on_meter_failure(job_id: str) -> str | None:
    # A telemetry outage must not swallow an existing reminder. The budget guard
    # is written before enabling a limit, so only opted-in jobs fail closed.
    from cron.jobs import get_job

    job = get_job(job_id)
    return _METER_UNAVAILABLE if job and job.get("routine_budget_guard") else None


def monitor_budget_reason(job_id: str) -> str | None:
    """Keep a blocked change eligible for the next monitor observation."""
    if not store_path().is_file():
        return None
    try:
        with store() as conn:
            state = read_state(conn, job_id)
            return budget_reason(state, month_usage(conn, job_id)) if state.get("budget") else None
    except (OSError, sqlite3.Error, ValueError):
        return _on_meter_failure(job_id)


def is_admission_error(error: str | None) -> bool:
    return bool(error and (error.startswith(_BUDGET_REACHED) or error == _METER_UNAVAILABLE))


def admit_turn(job_id: str, execution_id: str) -> tuple[str | None, str | None]:
    usage_id = "turn:" + execution_id
    try:
        with store(write=True) as conn:
            state = read_state(conn, job_id)
            reason = reserve(conn, job_id, usage_id, state)
            if reason == _ALREADY_REGISTERED:
                # The canonical owner decides whether it may re-enter a turn after a crash.
                # Preserve that policy while keeping observations for both admitted attempts.
                usage_id += ":" + uuid4().hex
                reason = reserve(conn, job_id, usage_id, state)
    except (OSError, sqlite3.Error, ValueError):
        logger.warning("Routine model admission could not read the usage ledger", exc_info=True)
        return None, _on_meter_failure(job_id)
    return (None, reason) if reason else (usage_id, None)


def settle_turn(usage_id: str, agent, result: dict | None) -> None:
    # A fresh cron agent's counters aggregate responses across the entire turn. A default
    # zero on an agent that received no usage is not a provider-reported zero.
    result = result or {}
    tokens = _count(getattr(agent, "session_total_tokens", None)) or _count(result.get("total_tokens"))
    calls = _count(getattr(agent, "session_api_calls", None)) or _count(result.get("api_calls"))
    try:
        settle(usage_id, tokens=tokens or None, calls=calls or None)
    except (OSError, sqlite3.Error):
        logger.warning("Could not record measured routine usage", exc_info=True)


def _count(value: object) -> int | None:
    return value if type(value) is int and 0 <= value < 2**63 else None


def settle(usage_id: str, *, tokens: int | None, calls: int | None) -> None:
    with store(write=True) as conn:
        conn.execute(
            """UPDATE usage SET tokens=?, calls=?
               WHERE id=? AND tokens IS NULL AND calls IS NULL""",
            (_count(tokens), _count(calls), usage_id),
        )
