"""Finding a project by what people call it, and where it lives on each machine.

Aliases and locations sit beside the project in ``projects.db``. A location's path belongs to its
host: it is stored as given, never expanded, checked or matched against this machine's folders
(those are ``project_folders``).
"""

from __future__ import annotations

import difflib
import re
import sqlite3
import time
from collections import defaultdict
from dataclasses import dataclass
from typing import Optional
from urllib.parse import urlsplit, urlunsplit

from hermes_cli import projects_db as pdb
from hermes_cli.sqlite_util import write_txn

_ABSOLUTE = re.compile(r"^(?:/|~|[A-Za-z]:[\\/]|\\\\)")
_CLOSEST = 3


@dataclass(frozen=True)
class Location:
    host: str
    path: str
    remote: Optional[str]
    verified_at: int

    @property
    def verified_on(self) -> str:
        return time.strftime("%Y-%m-%d", time.localtime(self.verified_at))

    def to_dict(self) -> dict:
        return {"host": self.host, "path": self.path, "remote": self.remote, "verified": self.verified_on}


def _key(text: str) -> str:
    return " ".join(str(text or "").split()).casefold()


def without_credentials(remote: str) -> str:
    """A git remote with no username, password or token in it."""
    remote = str(remote or "").strip()
    if "://" not in remote:
        return re.sub(r"^[^/]*@", "", remote)  # git@host:owner/repo
    try:
        url = urlsplit(remote)
        _ = url.port  # a password with a slash in it reads as a bad port
    except ValueError:
        raise ValueError("the git remote is not a valid URL") from None  # its text may hold a password
    return urlunsplit((url.scheme, url.netloc.rpartition("@")[2], url.path, "", ""))


def add_alias(conn: sqlite3.Connection, project_id: str, alias: str) -> str:
    """Let *alias* name the project. One that already names another project is refused,
    but an archived project gives up its own name: what replaced it can answer to that."""
    alias = " ".join(str(alias or "").split())
    if not alias:
        raise ValueError("alias must not be empty")
    with write_txn(conn):
        held = conn.execute("SELECT project_id, alias FROM project_aliases").fetchall()
        for project in pdb.list_projects(conn, include_archived=True):
            names = {_key(r["alias"]) for r in held if r["project_id"] == project.id}
            if not project.archived or project.id == project_id:
                names |= {_key(project.name), _key(project.slug)}
            if _key(alias) in names:
                if project.id == project_id:
                    return alias
                raise ValueError(f"'{alias}' already names project '{project.slug}'")
        conn.execute("INSERT INTO project_aliases (project_id, alias) VALUES (?, ?)", (project_id, alias))
    return alias


def remove_alias(conn: sqlite3.Connection, project_id: str, alias: str) -> bool:
    with write_txn(conn):
        held = conn.execute("SELECT alias FROM project_aliases WHERE project_id = ?", (project_id,)).fetchall()
        gone = [(r["alias"],) for r in held if _key(r["alias"]) == _key(alias)]
        conn.executemany("DELETE FROM project_aliases WHERE alias = ?", gone)
    return bool(gone)


def _place(host: str, path: str) -> tuple[str, str]:
    host, path = str(host or "").strip().lower(), str(path or "").strip()
    if not host or re.search(r"[\s/@:]", host):
        raise ValueError("host must be a machine name, such as 'archie'")
    if not _ABSOLUTE.match(path):
        raise ValueError(f"path must be absolute on {host}: {path!r}")
    return host, path.rstrip("/\\") or path


def set_location(conn: sqlite3.Connection, project_id: str, host: str, path: str, *, remote: Optional[str] = None) -> Location:
    """Record that the project was just seen at *path* on *host*. Without *remote* a known one is kept."""
    host, path = _place(host, path)
    remote = without_credentials(remote) if remote else None
    with write_txn(conn):
        conn.execute(
            "INSERT INTO project_locations (project_id, host, path, remote, verified_at) VALUES (?, ?, ?, ?, ?) "
            "ON CONFLICT(project_id, host, path) DO UPDATE SET remote = COALESCE(excluded.remote, remote), "
            "verified_at = excluded.verified_at", (project_id, host, path, remote or None, int(time.time())))
    return next(loc for loc in locations(conn).get(project_id, []) if (loc.host, loc.path) == (host, path))


def remove_location(conn: sqlite3.Connection, project_id: str, host: str, path: str) -> bool:
    host, path = _place(host, path)
    with write_txn(conn):
        cur = conn.execute("DELETE FROM project_locations WHERE project_id = ? AND host = ? AND path = ?",
                           (project_id, host, path))
    return cur.rowcount > 0


def aliases(conn: sqlite3.Connection) -> dict[str, list[str]]:
    """Every project's aliases, by project id."""
    out: dict[str, list[str]] = defaultdict(list)
    for row in conn.execute("SELECT project_id, alias FROM project_aliases ORDER BY alias"):
        out[row["project_id"]].append(row["alias"])
    return dict(out)


def locations(conn: sqlite3.Connection) -> dict[str, list[Location]]:
    """Every project's locations, by project id, the most recently verified first."""
    out: dict[str, list[Location]] = defaultdict(list)
    for row in conn.execute("SELECT * FROM project_locations ORDER BY verified_at DESC, host, path"):
        out[row["project_id"]].append(Location(row["host"], row["path"], row["remote"], row["verified_at"]))
    return dict(out)


def by_alias(conn: sqlite3.Connection, alias: str) -> Optional[pdb.Project]:
    key = _key(alias)
    for project_id, names in aliases(conn).items() if key else ():
        if key in map(_key, names):
            return pdb.get_project(conn, project_id)
    return None


def find(conn: sqlite3.Connection, query: str) -> tuple[list[pdb.Project], bool]:
    """``(projects, matched)``: those named exactly *query*, else those whose name, slug, aliases or
    description hold every word of it, else the closest few with ``matched`` False."""
    key = _key(query)
    if not key:
        raise ValueError("say what to find")
    named = aliases(conn)
    projects = pdb.list_projects(conn, include_archived=True)
    names = {p.id: [_key(n) for n in (p.name, p.slug, *named.get(p.id, []))] for p in projects}
    exact = sorted((p for p in projects if key in names[p.id]), key=lambda p: p.archived)
    if exact:
        return exact, True
    words = key.split()
    holding = [p for p in projects if all(w in " ".join([*names[p.id], _key(p.description or "")]) for w in words)]
    if holding:
        return holding, True

    def closeness(project: pdb.Project) -> float:
        parts = [part for name in names[project.id] for part in (name, *re.split(r"[\s_-]+", name)) if part]
        return max(difflib.SequenceMatcher(None, word, part).ratio() for word in (key, *words) for part in parts)

    return sorted(projects, key=closeness, reverse=True)[:_CLOSEST], False
