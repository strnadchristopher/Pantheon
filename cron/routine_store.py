"""Per-profile routine outcomes and attention items. Producers write only settled results."""

from contextlib import contextmanager
from datetime import datetime, timedelta
from pathlib import Path
from uuid import uuid4

from cron import routine_outcomes as outcomes
from hermes_cli.sqlite_util import open_db, transaction

_HISTORY_LIMIT = 20
_NON_NOTABLE_RETENTION = timedelta(days=30)
_SCHEMA = """
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS routine_outcomes (
    routine_id TEXT NOT NULL, execution_id TEXT NOT NULL, at TEXT NOT NULL,
    status TEXT NOT NULL, summary TEXT, fingerprint TEXT, session_id TEXT,
    notable INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (routine_id, execution_id)
);
CREATE INDEX IF NOT EXISTS routine_outcomes_by_time
    ON routine_outcomes (routine_id, at DESC);
CREATE INDEX IF NOT EXISTS routine_history_by_time
    ON routine_outcomes (routine_id, at DESC) WHERE notable=1;
CREATE TABLE IF NOT EXISTS routine_items (
    routine_id TEXT NOT NULL, kind TEXT NOT NULL, id TEXT NOT NULL UNIQUE,
    at TEXT NOT NULL, summary TEXT NOT NULL, session_id TEXT, fingerprint TEXT,
    dismissed INTEGER NOT NULL DEFAULT 0, ignored INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (routine_id, kind)
);
CREATE TABLE IF NOT EXISTS routine_preferences (
    routine_id TEXT PRIMARY KEY, notify TEXT, lifetime TEXT, renewed_at TEXT
);
COMMIT;
"""


@contextmanager
def ledger(home: Path, *, write: bool = False):
    from cron.jobs import _ensure_cron_dir, _secure_dir, _secure_file

    path = home / "cron" / "routines.db"
    if not write and not path.is_file():
        yield None
        return
    _ensure_cron_dir(path.parent)
    if write:
        _secure_dir(path.parent)
    conn = open_db(
        path,
        db_label="cron/routines.db",
        busy_timeout_ms=1000,
        synchronous_full=True,
        wal_lock_retries=3,
    )
    with transaction(conn):
        if write:
            _secure_file(path)
        ready = conn.execute(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='routine_preferences'"
        ).fetchone()
        if write:
            if not ready:
                conn.executescript(_SCHEMA)
            conn.execute("BEGIN IMMEDIATE")
        elif ready:
            conn.execute("BEGIN")
        yield conn if write or ready else None


def record(
    home: Path,
    routine_id: str,
    execution_id: str,
    outcome: outcomes.Outcome,
    *,
    at: str | None = None,
    session_id: str | None = None,
    attention: bool = True,
    briefing: bool = False,
) -> None:
    at = outcomes.instant(at) or outcomes.utc_now()
    with ledger(home, write=True) as conn:
        latest = latest_outcome(conn, routine_id)
        distinct = is_notable(conn, routine_id, outcome, latest=latest)
        changed = conn.execute(
            "INSERT OR IGNORE INTO routine_outcomes VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            (
                routine_id,
                execution_id,
                at,
                outcome.status,
                outcome.summary,
                outcome.fingerprint,
                session_id,
                distinct,
            ),
        ).rowcount
        if not changed or (latest and at < latest["at"]):
            return
        prefs = preferences(conn, routine_id)
        briefing = (
            (prefs["lifetime"] == "briefing") if prefs.get("lifetime") else briefing
        )
        _roll_up(conn, routine_id, outcome, at, session_id, attention, briefing)
        cutoff = (datetime.fromisoformat(at) - _NON_NOTABLE_RETENTION).isoformat(
            timespec="microseconds"
        )
        conn.execute(
            "DELETE FROM routine_outcomes WHERE routine_id=? AND at<? AND notable=0",
            (routine_id, cutoff),
        )


def is_notable(conn, routine_id, outcome: outcomes.Outcome, *, latest=None) -> bool:
    if outcome.status == "quiet":
        return False
    if conn is None:
        return True
    prior = conn.execute(
        "SELECT status, fingerprint FROM routine_outcomes WHERE routine_id=? AND notable=1 "
        "ORDER BY at DESC, rowid DESC LIMIT 1",
        (routine_id,),
    ).fetchone()
    if prior and (prior["status"], prior["fingerprint"]) == (
        outcome.status,
        outcome.fingerprint,
    ):
        return outcome.status == "failure" and (latest or latest_outcome(conn, routine_id))["status"] != "failure"
    return True


def _roll_up(conn, routine_id, outcome, at, session_id, attention, briefing):
    if outcome.status != "failure":
        conn.execute(
            "DELETE FROM routine_items WHERE routine_id=? AND kind='failure'",
            (routine_id,),
        )
    if outcome.status == "quiet":
        return
    kind = "briefing" if briefing and outcome.status == "change" else outcome.status
    if kind in ("briefing", "change"):
        conn.execute(
            "DELETE FROM routine_items WHERE routine_id=? AND kind IN ('change','briefing') AND kind!=?",
            (routine_id, kind),
        )
    if not attention:
        conn.execute(
            "DELETE FROM routine_items WHERE routine_id=? AND kind=?",
            (routine_id, kind),
        )
        return
    previous = item(conn, routine_id, kind)
    if previous and previous["fingerprint"] == outcome.fingerprint:
        return
    if previous and kind == "failure":
        conn.execute(
            "UPDATE routine_items SET at=?, summary=?, session_id=?, fingerprint=? WHERE id=?",
            (at, outcome.summary, session_id, outcome.fingerprint, previous["id"]),
        )
        return
    ignored = (
        previous["ignored"] + 1
        if previous and kind == "briefing" and not previous["dismissed"]
        else 0
    )
    put_item(
        conn,
        routine_id,
        kind,
        at,
        outcome.summary,
        session_id=session_id,
        fingerprint=outcome.fingerprint,
        ignored=ignored,
    )


def put_item(
    conn, routine_id, kind, at, summary, *, session_id=None, fingerprint=None, ignored=0
):
    conn.execute(
        "INSERT OR REPLACE INTO routine_items "
        "(routine_id, kind, id, at, summary, session_id, fingerprint, ignored) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        (routine_id, kind, uuid4().hex, at, summary, session_id, fingerprint, ignored),
    )


def execution_reference(home, execution_id):
    with ledger(home) as conn:
        if conn is None:
            return {}
        row = conn.execute(
            "SELECT routine_id, session_id FROM routine_outcomes WHERE execution_id=?",
            (execution_id,),
        ).fetchone()
    return {'id': row['routine_id'], 'session_id': row['session_id']} if row else {}


def latest_outcome(conn, routine_id):
    if conn is None:
        return None
    return conn.execute(
        "SELECT at, status, summary, session_id FROM routine_outcomes WHERE routine_id=? "
        "ORDER BY at DESC, rowid DESC LIMIT 1",
        (routine_id,),
    ).fetchone()


def history(conn, routine_id) -> list[dict]:
    if conn is None:
        return []
    return [
        dict(row)
        for row in conn.execute(
            "SELECT at, status, summary, session_id FROM routine_outcomes WHERE routine_id=? "
            "AND notable=1 ORDER BY at DESC, rowid DESC LIMIT ?",
            (routine_id, _HISTORY_LIMIT),
        )
    ]


def item(conn, routine_id, kind):
    if conn is None:
        return None
    return conn.execute(
        "SELECT * FROM routine_items WHERE routine_id=? AND kind=?", (routine_id, kind)
    ).fetchone()


def items(conn, routine_id):
    if conn is None:
        return []
    return conn.execute(
        "SELECT * FROM routine_items WHERE routine_id=? ORDER BY at DESC", (routine_id,)
    ).fetchall()


def preferences(conn, routine_id) -> dict:
    if conn is None:
        return {}
    row = conn.execute(
        "SELECT notify, lifetime, renewed_at FROM routine_preferences WHERE routine_id=?",
        (routine_id,),
    ).fetchone()
    return dict(row) if row else {}


def set_notify(conn, routine_id, value):
    conn.execute(
        "INSERT INTO routine_preferences (routine_id, notify) VALUES (?, ?) "
        "ON CONFLICT (routine_id) DO UPDATE SET notify=excluded.notify",
        (routine_id, value),
    )


def renew(conn, routine_id, at, lifetime=None):
    conn.execute(
        "INSERT INTO routine_preferences (routine_id, renewed_at, lifetime) VALUES (?, ?, ?) "
        "ON CONFLICT (routine_id) DO UPDATE SET renewed_at=excluded.renewed_at, "
        "lifetime=coalesce(excluded.lifetime, routine_preferences.lifetime)",
        (routine_id, at, lifetime),
    )
    conn.execute(
        "DELETE FROM routine_items WHERE routine_id=? AND kind='decision'",
        (routine_id,),
    )
    conn.execute(
        "UPDATE routine_items SET ignored=0 WHERE routine_id=? AND kind='briefing'",
        (routine_id,),
    )
    if lifetime is not None:
        old_kind = "change" if lifetime == "briefing" else "briefing"
        conn.execute(
            "DELETE FROM routine_items WHERE routine_id=? AND kind=?",
            (routine_id, old_kind),
        )
