"""Which full-text indexes of state.db are usable, and the bounded merge that keeps them compact."""

from __future__ import annotations

import sqlite3
from typing import TYPE_CHECKING, Any, Optional

if TYPE_CHECKING:
    from ._holder import StoreHolder

_FTS_TABLES = ("messages_fts", "messages_fts_trigram")


def _positive_int(name: str, value: Any) -> None:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{name} must be an integer")
    if value <= 0:
        raise ValueError(f"{name} must be greater than zero")


def _fts_table_exists(holder: StoreHolder, name: str) -> bool:
    """True if an FTS5 virtual table is queryable ("no such table" and "vtable
    constructor failed" — missing tokenizer / mid-teardown — both count as not)."""
    conn = holder._conn
    if conn is None:
        return False
    try:
        conn.execute(f"SELECT 1 FROM {name} LIMIT 0")
        return True
    except sqlite3.DatabaseError:
        return False


def _present_fts_tables(holder: StoreHolder) -> list[str]:
    """Queryable FTS tables (caller holds ``self._lock``)."""
    return [tbl for tbl in _FTS_TABLES if _fts_table_exists(holder, tbl)]


def _merge_fts_incrementally(holder: StoreHolder, *, max_pages: int, max_commands: Optional[int] = None) -> int:
    """Run bounded FTS5 ``'merge'`` commands against each present index. A positive merge rank
    stops after ~that many output pages, so each command holds the write lock for
    milliseconds regardless of index size (``'optimize'`` takes 9-18 s per index on a
    10 GB DB). ``usermerge`` is lowered to its minimum of 2 (persisted in ``%_config``,
    once per instance) so a merge acts on ANY level with >= 2 segments; at the default
    4 a fragmented index cannot converge. Up to *max_commands* per index, stopping on
    the no-progress signal ``total_changes`` delta < 2 (the INSERT itself is 1). Each
    command is its own implicit transaction, so processes interleave mid-pass. Missing
    tables are skipped (optimize_fts_storage drops + backfills them live); other SQLite
    errors propagate. Returns commands executed."""
    _positive_int("max_pages", max_pages)
    if max_commands is None:
        max_commands = holder._FTS_MERGE_COMMANDS_PER_PASS
    _positive_int("max_commands", max_commands)
    executed = 0
    with holder._lock:
        conn = holder._conn
        if conn is None:
            return 0
        tables = _present_fts_tables(holder)
        if not holder._fts_usermerge_floor_applied:
            for tbl in tables:
                conn.execute(f"INSERT INTO {tbl}({tbl}, rank) VALUES('usermerge', 2)")
            holder._fts_usermerge_floor_applied = True
    for tbl in tables:
        for _ in range(max_commands):
            with holder._lock:  # one command per hold: this process's other writers run in between
                conn = holder._conn
                if conn is None:
                    return executed
                before = conn.total_changes
                conn.execute(f"INSERT INTO {tbl}({tbl}, rank) VALUES('merge', ?)", (max_pages,))
                progressed = conn.total_changes - before >= 2
            executed += 1
            if not progressed:
                break
    return executed
