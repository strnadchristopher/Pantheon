"""Asks: what a routine needs the person to do, in plain words, one per stable key.

Two producers write here:

* a script, by printing one line per ask on stdout (see ``cron/routine_asks.md``)::

      PANTHEON_ASK {"key": "new-port", "subject": "Time for a new qBittorrent port",
                    "body": "Get one from Windscribe.", "actions": [{"label": "Open Windscribe",
                    "url": "https://windscribe.com/myaccount#porteightyforwarding"}]}

  A run that raises an ask is not a failed run. A later run that finishes without raising the
  same key clears it (the condition went away).
* the repair run (``cron/routine_repair.py``), when it cannot fix a failure on its own. Those asks
  clear when the routine runs green again.

Same routine + same key is one row: raising it again while it is open only refreshes it, so the
person is told once. ``reminder`` counts whole reminder periods since it opened; the attention
watcher folds it into its notification key, so a still-open ask reminds at most once per period
(``cron.routine_ask_remind_hours``, default 24). Rows live in the profile's ``cron/routines.db``.
"""

from __future__ import annotations

import json
import logging
import re
from datetime import datetime
from pathlib import Path

from cron import plain_notice, routine_outcomes as outcomes, routine_store as store

logger = logging.getLogger(__name__)

MARKER = "PANTHEON_ASK"
SOURCES = ("script", "repair")
MAX_ACTIONS = 3
DEFAULT_REMIND_HOURS = 24.0
_KEY = re.compile(r"[^a-z0-9]+")
_LINE = re.compile(rf"^\s*{MARKER}\s+(\{{.*\}})\s*$")
_SCHEMA = """CREATE TABLE IF NOT EXISTS routine_asks (
    routine_id TEXT NOT NULL, key TEXT NOT NULL, source TEXT NOT NULL,
    subject TEXT NOT NULL, body TEXT NOT NULL, actions TEXT NOT NULL DEFAULT '[]',
    note TEXT, opened_at TEXT NOT NULL, seen_at TEXT NOT NULL, cleared_at TEXT,
    PRIMARY KEY (routine_id, key)
)"""


def ensure_schema(conn) -> None:
    conn.execute(_SCHEMA)


def _has_table(conn) -> bool:
    return conn is not None and conn.execute(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='routine_asks'").fetchone() is not None


def normalize_key(value, fallback: str) -> str:
    key = _KEY.sub("-", str(value or fallback or "").lower()).strip("-")[:80]
    return key or "ask"


def _action(raw) -> dict | None:
    if not isinstance(raw, dict):
        return None
    label = " ".join(str(raw.get("label") or "").split())[:40]
    if not label:
        return None
    url = str(raw.get("url") or "").strip()
    if url:
        return {"label": label, "url": url} if re.match(r"^https?://\S+$", url) and len(url) <= 500 else None
    if raw.get("run") is True:
        return {"label": label, "run": True}
    return None


def clean_actions(raw) -> list[dict]:
    if not isinstance(raw, list):
        return []
    return [action for action in map(_action, raw) if action][:MAX_ACTIONS]


def parse(raw: dict, *, title: str | None = None) -> dict | None:
    """One validated ask from a decoded payload, its copy forced plain; None when unusable."""
    if not isinstance(raw, dict):
        return None
    subject, body, plain = plain_notice.ensure(raw.get("subject"), raw.get("body"), title=title)
    if not plain:
        logger.warning("Routine ask copy was not plain enough; using the fallback (%s)",
                       "; ".join(plain_notice.problems(raw.get("subject"), raw.get("body"))))
    key = normalize_key(raw.get("key"), str(raw.get("subject") or ""))
    return {"key": key, "subject": subject, "body": body, "actions": clean_actions(raw.get("actions"))}


def from_script_output(output: str | None, *, title: str | None = None) -> tuple[list[dict], str]:
    """``(asks, rest)``: the ``PANTHEON_ASK`` lines a script printed, and its other stdout."""
    asks, rest = [], []
    for line in str(output or "").splitlines():
        match = _LINE.match(line)
        if match is None:
            rest.append(line)
            continue
        try:
            ask = parse(json.loads(match.group(1)), title=title)
        except ValueError:
            ask = None
        if ask is None:
            logger.warning("Ignoring a malformed %s line", MARKER)
            continue
        asks = [existing for existing in asks if existing["key"] != ask["key"]] + [ask]
    return asks, "\n".join(rest).strip()


def raise_asks(home: Path, routine_id: str, asks: list[dict], *, source: str, note: str | None = None) -> None:
    with store.ledger(home, write=True) as conn:
        upsert(conn, routine_id, asks, source=source, note=note)


def upsert(conn, routine_id: str, asks: list[dict], *, source: str, note: str | None = None) -> None:
    """Open (or refresh) ``asks`` inside the caller's ledger transaction."""
    if source not in SOURCES:
        raise ValueError(f"unknown ask source {source!r}")
    ensure_schema(conn)
    now = outcomes.utc_now()
    for ask in asks:
        conn.execute(
            """INSERT INTO routine_asks
               (routine_id, key, source, subject, body, actions, note, opened_at, seen_at, cleared_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)
               ON CONFLICT (routine_id, key) DO UPDATE SET
                 source=excluded.source, subject=excluded.subject, body=excluded.body,
                 actions=excluded.actions, note=excluded.note, seen_at=excluded.seen_at,
                 opened_at=CASE WHEN routine_asks.cleared_at IS NULL THEN routine_asks.opened_at
                                ELSE excluded.opened_at END,
                 cleared_at=NULL""",
            (routine_id, ask["key"], source, ask["subject"], ask["body"],
             json.dumps(ask.get("actions") or []), note, now, now),
        )


def clear(home: Path, routine_id: str, *, source: str | None = None, keep=(), key: str | None = None) -> int:
    """Clear open asks of ``routine_id`` (only ``source``'s, only ``key``), except the keys in ``keep``."""
    if not (home / "cron" / "routines.db").is_file():
        return 0
    with store.ledger(home, write=True) as conn:
        return clear_in(conn, routine_id, source=source, keep=keep, key=key)


def clear_in(conn, routine_id: str, *, source: str | None = None, keep=(), key: str | None = None) -> int:
    ensure_schema(conn)
    query = "UPDATE routine_asks SET cleared_at=? WHERE routine_id=? AND cleared_at IS NULL"
    params: list = [outcomes.utc_now(), routine_id]
    if source is not None:
        query += " AND source=?"
        params.append(source)
    if key is not None:
        query += " AND key=?"
        params.append(key)
    keep = list(keep)
    if keep:
        query += f" AND key NOT IN ({','.join('?' * len(keep))})"
        params.extend(keep)
    return int(conn.execute(query, params).rowcount or 0)


def open_asks(conn, routine_id: str) -> list[dict]:
    if not _has_table(conn):
        return []
    rows = conn.execute(
        "SELECT * FROM routine_asks WHERE routine_id=? AND cleared_at IS NULL ORDER BY opened_at DESC, key",
        (routine_id,),
    ).fetchall()
    found = []
    for row in rows:
        try:
            actions = clean_actions(json.loads(row["actions"] or "[]"))
        except ValueError:
            actions = []
        found.append({key: row[key] for key in ("key", "source", "subject", "body", "note", "opened_at", "seen_at")}
                     | {"actions": actions})
    return found


def remind_hours() -> float:
    try:
        from hermes_cli.config import load_config_readonly

        cron = (load_config_readonly() or {}).get("cron")
        value = float(cron.get("routine_ask_remind_hours", DEFAULT_REMIND_HOURS)) if isinstance(cron, dict) else DEFAULT_REMIND_HOURS
    except (TypeError, ValueError, OSError):
        value = DEFAULT_REMIND_HOURS
    return value if value > 0 else 0.0


def reminder(opened_at: str, now: str, hours: float) -> int:
    """How many whole reminder periods this ask has been open (0 = first notice). 0 hours: never remind."""
    if hours <= 0:
        return 0
    try:
        elapsed = (datetime.fromisoformat(now) - datetime.fromisoformat(opened_at)).total_seconds()
    except (TypeError, ValueError):
        return 0
    return max(0, int(elapsed // (hours * 3600)))


def observe_script_run(job: dict, ok: bool, output: str | None) -> str | None:
    """Record the asks a script-only run raised. Returns the run's remaining output when it raised
    any (the run then counts as a quiet success), else None. A clean run clears the script's asks."""
    from hermes_constants import get_hermes_home

    try:
        asks, rest = from_script_output(output, title=job.get("title") or job.get("name"))
        home = get_hermes_home()
        if asks:
            raise_asks(home, job["id"], asks, source="script")
            clear(home, job["id"], source="script", keep=[ask["key"] for ask in asks])
            return "\n".join([*(f"Asked: {ask['subject']} ({ask['body']})" for ask in asks), rest]).strip()
        if ok:
            clear(home, job["id"], source="script")
    except Exception:  # health: allow BLE001 -- the ask ledger never decides whether a run succeeded
        logger.warning("Could not record the asks of routine %s", job.get("id"), exc_info=True)
    return None
