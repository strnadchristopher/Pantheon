"""Per-profile state for the desktop's session assists: Auto routing, project detection and prompt enhancement.

``$HERMES_HOME/session_assist.db`` keeps what the session store has no column for:

* ``sessions``: one row per assisted session. ``auto_state`` is ``pending`` (Auto chat, not routed
  yet), ``routed`` (pinned by Auto routing), ``fallback`` (routing found no answer; the creation pin
  stands) or ``manual`` (the user picked a model). ``project_checks`` counts the prompts project
  detection has looked at; ``project_sent`` is the ``<project_id>:<instructions digest>`` the agent
  last received.
* ``submissions``: the text a user typed when the stored user message differs from it.
"""
from __future__ import annotations

import contextlib
import hashlib
import sqlite3
import time
from pathlib import Path
from typing import Optional

from hermes_cli.sqlite_util import open_db, write_txn

SCHEMA_SQL = """
CREATE TABLE IF NOT EXISTS sessions (
    session_id      TEXT PRIMARY KEY,
    auto_state      TEXT,
    provider        TEXT,
    model           TEXT,
    effort          TEXT,
    tier            TEXT,
    reason          TEXT,
    project_checks  INTEGER NOT NULL DEFAULT 0,
    project_sent    TEXT,
    updated_at      REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS submissions (
    session_id     TEXT NOT NULL,
    input_id       TEXT NOT NULL,
    original_text  TEXT NOT NULL,
    sent_text      TEXT NOT NULL,
    enhanced       INTEGER NOT NULL DEFAULT 0,
    created_at     REAL NOT NULL,
    PRIMARY KEY (session_id, input_id)
);
"""

_COLUMNS = ("auto_state", "provider", "model", "effort", "tier", "reason", "project_checks", "project_sent")
# Project detection keeps looking at a project-less chat's prompts until this many have been seen.
PROJECT_CHECK_LIMIT = 3


def db_path(home: Path | str) -> Path:
    return Path(home) / "session_assist.db"


def _initialize(conn: sqlite3.Connection) -> None:
    conn.executescript(SCHEMA_SQL)


@contextlib.contextmanager
def connect(home: Path | str):
    conn = open_db(db_path(home), db_label="session_assist.db", initialize=_initialize)
    try:
        yield conn
    finally:
        with contextlib.suppress(Exception):
            conn.close()


def get(home: Path | str, session_id: str) -> dict:
    if not db_path(home).exists():
        return {}
    with connect(home) as conn:
        row = conn.execute("SELECT * FROM sessions WHERE session_id = ?", (session_id,)).fetchone()
    return dict(row) if row else {}


def update(home: Path | str, session_id: str, **fields) -> None:
    unknown = set(fields) - set(_COLUMNS)
    if unknown:
        raise ValueError(f"unknown session assist fields: {sorted(unknown)}")
    with connect(home) as conn, write_txn(conn):
        conn.execute("INSERT OR IGNORE INTO sessions (session_id, updated_at) VALUES (?, ?)", (session_id, time.time()))
        if fields:
            sets = ", ".join(f"{key} = ?" for key in fields)
            conn.execute(f"UPDATE sessions SET {sets}, updated_at = ? WHERE session_id = ?",
                         [*fields.values(), time.time(), session_id])


def bump_project_checks(home: Path | str, session_id: str) -> int:
    """Count one more prompt seen by project detection; returns the new count."""
    with connect(home) as conn, write_txn(conn):
        conn.execute("INSERT OR IGNORE INTO sessions (session_id, updated_at) VALUES (?, ?)", (session_id, time.time()))
        conn.execute("UPDATE sessions SET project_checks = project_checks + 1 WHERE session_id = ?", (session_id,))
        row = conn.execute("SELECT project_checks FROM sessions WHERE session_id = ?", (session_id,)).fetchone()
    return int(row[0])


def record_submission(home: Path | str, session_id: str, input_id: str, original: str, sent: str, *, enhanced: bool) -> None:
    with connect(home) as conn, write_txn(conn):
        conn.execute(
            "INSERT OR REPLACE INTO submissions (session_id, input_id, original_text, sent_text, enhanced, created_at) "
            "VALUES (?, ?, ?, ?, ?, ?)", (session_id, input_id, original, sent, int(enhanced), time.time()))


def submission(home: Path | str, session_id: str, input_id: str) -> Optional[dict]:
    if not db_path(home).exists():
        return None
    with connect(home) as conn:
        row = conn.execute("SELECT * FROM submissions WHERE session_id = ? AND input_id = ?",
                           (session_id, input_id)).fetchone()
    return dict(row) if row else None


def submissions_for(home: Path | str, session_ids: list[str]) -> dict[str, dict]:
    """``{input_id: row}`` for the given sessions (a transcript may span a compression lineage)."""
    if not session_ids or not db_path(home).exists():
        return {}
    marks = ",".join("?" * len(session_ids))
    with connect(home) as conn:
        rows = conn.execute(f"SELECT * FROM submissions WHERE session_id IN ({marks})", session_ids).fetchall()
    return {row["input_id"]: dict(row) for row in rows}


def project_digest(project_id: str, instructions: str) -> str:
    return f"{project_id}:{hashlib.sha256((instructions or '').encode()).hexdigest()[:16]}"


def try_get(home: Path | str, session_id: str) -> dict:
    """``get`` for read paths that must never fail (listing, info)."""
    try:
        return get(home, session_id)
    except (sqlite3.Error, OSError):
        return {}
