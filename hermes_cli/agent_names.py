"""First names for Project Managers and the agents that own project threads.

A name is stored once in ``projects.db`` and never changes: ``projects.manager_name`` for a project's
manager, ``thread_agents`` for a thread, keyed by the session it was created as.
"""
from functools import lru_cache
import json
from pathlib import Path
import secrets
import sqlite3
import time
from collections import Counter

from hermes_cli.sqlite_util import write_txn

_DATA = Path(__file__).parent / 'data' / 'agent_names.json'


@lru_cache(maxsize=1)
def names() -> tuple[str, ...]:
    return tuple(json.loads(_DATA.read_text(encoding='utf-8-sig')))


def _pick(used: Counter, taken: set[str]) -> str:
    """A random name nobody holds now, from those handed out least often; past the end of the list,
    names repeat rather than run out."""
    free = [name for name in names() if name not in taken] or list(names())
    least = min(used[name] for name in free)
    return secrets.choice([name for name in free if used[name] == least])


def _manager_names(conn: sqlite3.Connection) -> list[str]:
    return [row[0] for row in conn.execute('SELECT manager_name FROM projects WHERE manager_name IS NOT NULL')]


def _used(conn: sqlite3.Connection) -> Counter:
    return Counter([*_manager_names(conn), *(row[0] for row in conn.execute('SELECT name FROM thread_agents'))])


def pick_manager_name(conn: sqlite3.Connection) -> str:
    """A name for a new project's manager. The caller holds the write transaction."""
    return _pick(_used(conn), set(_manager_names(conn)))


def name_managers(conn: sqlite3.Connection) -> None:
    """Name the manager of every project that has none yet. A name already given is never replaced."""
    unnamed = 'SELECT id FROM projects WHERE manager_name IS NULL ORDER BY created_at, id'
    if conn.execute(unnamed).fetchone() is None:
        return
    with write_txn(conn):
        for row in conn.execute(unnamed).fetchall():
            conn.execute('UPDATE projects SET manager_name=? WHERE id=? AND manager_name IS NULL',
                         (pick_manager_name(conn), row[0]))


def manager_name(conn: sqlite3.Connection, project_id: str) -> str | None:
    """The manager's name; a project an older process added without one gets it here."""
    query = 'SELECT manager_name FROM projects WHERE id=?'
    row = conn.execute(query, (project_id,)).fetchone()
    if row is not None and row[0] is None:
        name_managers(conn)
        row = conn.execute(query, (project_id,)).fetchone()
    return row[0] if row is not None else None


def name_thread(conn: sqlite3.Connection, session_id: str) -> str:
    """The thread's agent name, given on the first call. Unfinished threads never share one while the
    list lasts, nor does a thread take a manager's."""
    with write_txn(conn):
        row = conn.execute('SELECT name FROM thread_agents WHERE session_id=?', (session_id,)).fetchone()
        if row is not None:
            return row[0]
        now = int(time.time())
        # A thread created moments ago may not have its card yet.
        active = {row[0] for row in conn.execute(
            """SELECT a.name FROM thread_agents a LEFT JOIN project_cards c ON c.session_id=a.session_id
               WHERE (c.id IS NULL AND a.created_at>?) OR (c.status!='done' AND c.dismissed_at IS NULL)""",
            (now - 3600,))}
        name = _pick(_used(conn), active | set(_manager_names(conn)))
        conn.execute('INSERT INTO thread_agents(session_id,name,created_at) VALUES(?,?,?)', (session_id, name, now))
        return name


def thread_names(conn: sqlite3.Connection, session_ids) -> dict[str, str]:
    """``{session id: agent name}`` for the named threads among *session_ids*."""
    ids = list(dict.fromkeys(sid for sid in session_ids if sid))
    found: dict[str, str] = {}
    for start in range(0, len(ids), 500):
        batch = ids[start:start + 500]
        marks = ','.join('?' * len(batch))
        found.update((row[0], row[1]) for row in conn.execute(
            f'SELECT session_id, name FROM thread_agents WHERE session_id IN ({marks})', batch))
    return found
