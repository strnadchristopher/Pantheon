"""Per-profile first-class Project store.

The schema is small and additive: column additions go through ``add_column_if_missing`` so
opening an old DB is always safe.
"""

from __future__ import annotations

import contextlib
import os
import re
import secrets
import sqlite3
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Iterable, List, Optional

from hermes_cli import agent_names
from hermes_cli.sqlite_util import add_column_if_missing as _add_column_if_missing, open_db, write_txn
from hermes_constants import get_hermes_home


def projects_db_path() -> Path:
    """The per-profile projects DB path (``$HERMES_HOME/projects.db``)."""
    return get_hermes_home() / "projects.db"


SCHEMA_SQL = """
CREATE TABLE IF NOT EXISTS projects (
    id            TEXT PRIMARY KEY,
    slug          TEXT NOT NULL UNIQUE,
    name          TEXT NOT NULL,
    description   TEXT,
    icon          TEXT,
    color         TEXT,
    board_slug    TEXT,
    primary_path  TEXT,
    manager_notes TEXT CHECK(length(manager_notes) <= 4000),
    created_at    INTEGER NOT NULL,
    archived      INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS project_folders (
    project_id  TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    label       TEXT,
    is_primary  INTEGER NOT NULL DEFAULT 0,
    added_at    INTEGER NOT NULL,
    PRIMARY KEY (project_id, path)
);

CREATE INDEX IF NOT EXISTS idx_project_folders_path
    ON project_folders(path);

-- What else a project is called, and where it lives on each machine (hermes_cli/project_places.py).
-- A location's path belongs to its host; only project_folders holds paths on this one.
CREATE TABLE IF NOT EXISTS project_aliases (
    project_id  TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    alias       TEXT PRIMARY KEY COLLATE NOCASE
);

CREATE TABLE IF NOT EXISTS project_locations (
    project_id   TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    host         TEXT NOT NULL,
    path         TEXT NOT NULL,
    remote       TEXT,
    verified_at  INTEGER NOT NULL,
    PRIMARY KEY (project_id, host, path)
);

CREATE TABLE IF NOT EXISTS project_meta (
    key    TEXT PRIMARY KEY,
    value  TEXT
);

CREATE TABLE IF NOT EXISTS project_cards (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    owner TEXT NOT NULL,
    session_id TEXT UNIQUE,
    create_key TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    body TEXT NOT NULL,
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    detail TEXT,
    model TEXT,
    attempt TEXT,
    prior_seq INTEGER NOT NULL DEFAULT 0,
    pr TEXT,
    created_at INTEGER,
    moved_at INTEGER,
    dismissed_at INTEGER,
    completed_by TEXT,
    completed_seq INTEGER,
    scan_mark INTEGER,
    attachments TEXT,
    chat_archived INTEGER,
    goal TEXT,
    result TEXT,
    reviewed_at INTEGER,
    PRIMARY KEY(project_id, id)
);

-- What the person asked the main agent for (gateway/work.py): a handoff to a Project Manager, by the turn that
-- took it, or an assignment outside projects, by its chat.
CREATE TABLE IF NOT EXISTS work_items (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    asked TEXT NOT NULL,
    session_id TEXT NOT NULL,
    model TEXT,
    effort TEXT,
    result TEXT,
    created_at INTEGER NOT NULL,
    reviewed_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_project_cards_shelved ON project_cards(session_id) WHERE status='todo';

-- The agent that owns a project thread (hermes_cli/agent_names.py), kept apart from its card, which
-- can be deleted while the chat lives on. ``session_id`` is the one the thread was created as.
CREATE TABLE IF NOT EXISTS thread_agents (
    session_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS project_board_versions (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    version INTEGER NOT NULL
);

CREATE TRIGGER IF NOT EXISTS project_cards_version_insert AFTER INSERT ON project_cards BEGIN
    INSERT INTO project_board_versions VALUES (NEW.project_id, 1)
    ON CONFLICT(project_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER IF NOT EXISTS project_cards_version_update AFTER UPDATE ON project_cards
WHEN NEW.revision IS NOT OLD.revision OR NEW.title IS NOT OLD.title BEGIN
    INSERT INTO project_board_versions VALUES (NEW.project_id, 1)
    ON CONFLICT(project_id) DO UPDATE SET version=version+1;
    INSERT INTO project_board_versions SELECT OLD.project_id, 1 WHERE OLD.project_id != NEW.project_id
    ON CONFLICT(project_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER IF NOT EXISTS project_cards_version_delete AFTER DELETE ON project_cards
WHEN EXISTS (SELECT 1 FROM projects WHERE id=OLD.project_id) BEGIN
    INSERT INTO project_board_versions VALUES (OLD.project_id, 1)
    ON CONFLICT(project_id) DO UPDATE SET version=version+1;
END;

CREATE TABLE IF NOT EXISTS project_manager_notices (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    facts TEXT NOT NULL,
    observed_at REAL NOT NULL,
    noted INTEGER NOT NULL DEFAULT 0,
    announce INTEGER NOT NULL DEFAULT 0,
    batch TEXT,
    home_kind TEXT,
    PRIMARY KEY(project_id, id)
);

-- A project's decision ledger (hermes_cli/project_decisions.py): what was decided and why.
-- Corrections are compare-and-swap on revision; a dismissal keeps the row until restored.
CREATE TABLE IF NOT EXISTS project_decisions (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    owner TEXT NOT NULL,
    decision TEXT NOT NULL,
    rationale TEXT NOT NULL DEFAULT '',
    revision INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    dismissed_at INTEGER,
    PRIMARY KEY(project_id, id)
);

-- What a day's finished work amounted to (gateway/daily_results.py), written by a small model from the
-- candidates behind ``fingerprint``. ``judged`` maps a session to its outcome line, or null for noise.
CREATE TABLE IF NOT EXISTS daily_results (
    owner TEXT NOT NULL,
    day TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    summary TEXT NOT NULL,
    judged TEXT NOT NULL,
    generated_at INTEGER NOT NULL,
    PRIMARY KEY(owner, day)
);

-- What threads made (hermes_cli/artifacts.py). ``path`` is the kept copy under ``<home>/artifacts``, or a URL.
CREATE TABLE IF NOT EXISTS artifacts (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    path TEXT NOT NULL,
    size INTEGER,
    created_at REAL NOT NULL
);

-- Git repos found by scanning the filesystem (desktop "repo-first" discovery).
-- Cached here so the overview is instant after the first scan instead of
-- re-walking the disk every time the Projects view opens.
CREATE TABLE IF NOT EXISTS discovered_repos (
    root          TEXT PRIMARY KEY,
    label         TEXT,
    last_seen     INTEGER NOT NULL
);
"""

# Lowercase alphanumerics, hyphens, underscores; 1-64 chars; no leading separator. Strict enough to
# stop traversal/path separators, loose enough for kebab-case. Display formatting lives in ``name``.
_SLUG_RE = re.compile(r"^[a-z0-9][a-z0-9\-_]{0,63}$")
# Deterministic branch slug: lowercase, separators collapsed, capped.
_BRANCH_SAFE_RE = re.compile(r"[^a-z0-9._-]+")
_INITIALIZED_PATHS: set[str] = set()
# TEXT columns added to `projects` after v1; re-applied idempotently on every open so a legacy DB
# upgrades in place.
_OPTIONAL_PROJECT_COLUMNS = ("board_slug", "primary_path", "icon", "color", "instructions")
# Nullable TEXT columns that may be absent from a legacy row.
_OPTIONAL_ROW_FIELDS = ("description", "icon", "color", "board_slug", "primary_path", "instructions", "manager_name")
# Desktop project colors: mid-lightness hues that keep contrast on dark, light and glass
# backgrounds. ``pick_color`` hands out the first one no project uses yet.
PALETTE = ("#4f9dff", "#34c38f", "#f5a524", "#f25f7a", "#a78bfa", "#2dd4bf", "#fb7c3c", "#e879c9",
           "#84cc16", "#94a3b8")
# When a card was made, last changed column, and left the board (Done, dismissed).
_CARD_TIME_COLUMNS = ("created_at", "moved_at", "dismissed_at")
# Declared completion ('agent' or 'user', and the admission seq it covers), how far the card's chat
# was scanned for pull requests it opened (a messages row id), and whether its move to Done archived
# the chat (gateway/project_board_archive.py). ``request`` is the manager turn that asked for the work
# (gateway/project_requests.py), ``goal`` the bigger goal it serves, which lists it
# with its siblings. ``result`` is what its agent said it delivered and ``reviewed_at`` when the person saw it
# (gateway/work.py). Legacy rows keep NULL: none yet.
_CARD_STATE_COLUMNS = (("completed_by", "TEXT"), ("completed_seq", "INTEGER"), ("scan_mark", "INTEGER"),
                       ("attachments", "TEXT"), ("chat_archived", "INTEGER"), ("request", "TEXT"),
                       ("goal", "TEXT"), ("result", "TEXT"), ("reviewed_at", "INTEGER"))
_ACTIVE_META_KEY = "active_id"
# Bumped when the board learns to recognise more ways a chat opens a pull request (``gh -R … pr
# create``): cards with no link are rescanned once from their first message.
_PR_SCAN_META_KEY = "pr_scan_version"
_PR_SCAN_VERSION = "2"
_DISCOVERY_POLICY_META_KEY = "repo_discovery_policy"


def _slugify(name: str) -> str:
    """Derive a slug candidate from a human name (best-effort)."""
    s = re.sub(r"[^a-z0-9]+", "-", str(name or "").strip().lower()).strip("-_")
    return s[:64].strip("-_") or "project"


def normalize_slug(slug: Optional[str]) -> Optional[str]:
    """Lowercase + strip a slug; validate; return ``None`` for empty."""
    s = str(slug).strip().lower() if slug is not None else ""
    if not s:
        return None
    if not _SLUG_RE.match(s):
        raise ValueError(
            f"invalid project slug {slug!r}: must be 1-64 chars, lowercase "
            f"alphanumerics / hyphens / underscores, not starting with "
            f"'-' or '_'"
        )
    return s


def _now() -> int:
    return int(time.time())


def _normalize_path(path: str) -> str:
    """Absolute, user-expanded, separator-normalized path (no trailing sep)."""
    p = os.path.abspath(os.path.expanduser(str(path).strip()))
    return p.rstrip("/\\") or p


def connect(db_path: Optional[Path] = None) -> sqlite3.Connection:
    """Open (and initialize if needed) the per-profile projects DB.

    WAL with DELETE fallback for network filesystems (``hermes_state`` helper). Schema init is
    idempotent (``CREATE TABLE IF NOT EXISTS`` + additive migrations) and cached per-path per-process.
    """
    path = db_path if db_path is not None else projects_db_path()
    resolved = str(path.resolve())

    def _initialize(conn: sqlite3.Connection) -> None:
        if resolved in _INITIALIZED_PATHS:
            return
        conn.executescript(SCHEMA_SQL)
        cols = {row["name"] for row in conn.execute("PRAGMA table_info(projects)")}
        for col in (*_OPTIONAL_PROJECT_COLUMNS, "repo", "base_branch", "pr_mode", "quick_check", "manager_name"):
            if col not in cols:
                _add_column_if_missing(conn, "projects", col, f"{col} TEXT")
        if "manager_notes" not in cols:
            _add_column_if_missing(conn, "projects", "manager_notes",
                                   "manager_notes TEXT CHECK(length(manager_notes) <= 4000)")
        if "auto_created" not in cols:
            _add_column_if_missing(conn, "projects", "auto_created", "auto_created INTEGER NOT NULL DEFAULT 0")
        # Card timestamps (epoch seconds) arrived after v1; legacy rows keep NULL, meaning unknown.
        card_cols = {row["name"] for row in conn.execute("PRAGMA table_info(project_cards)")}
        for col in _CARD_TIME_COLUMNS:
            if col not in card_cols:
                _add_column_if_missing(conn, "project_cards", col, f"{col} INTEGER")
        for col, kind in _CARD_STATE_COLUMNS:
            if col not in card_cols:
                _add_column_if_missing(conn, "project_cards", col, f"{col} {kind}")
                if col == "reviewed_at":  # what finished before reviews existed is history, not a pile to review
                    with write_txn(conn):
                        conn.execute("UPDATE project_cards SET reviewed_at=coalesce(moved_at, created_at, 0) "
                                     "WHERE status='done'")
        if "home_kind" not in {row["name"] for row in conn.execute("PRAGMA table_info(project_manager_notices)")}:
            _add_column_if_missing(conn, "project_manager_notices", "home_kind", "home_kind TEXT")
        conn.execute("""CREATE INDEX IF NOT EXISTS idx_project_manager_home_pending
                        ON project_manager_notices(observed_at) WHERE home_kind IS NOT NULL AND (noted=0 OR announce=1)""")
        if _get_meta(conn, _PR_SCAN_META_KEY) != _PR_SCAN_VERSION:
            # The pull request matcher learned more forms: unlinked cards read their chats again.
            with write_txn(conn):
                conn.execute("UPDATE project_cards SET scan_mark = NULL WHERE pr IS NULL")
                _upsert_meta_locked(conn, _PR_SCAN_META_KEY, _PR_SCAN_VERSION)
        agent_names.name_managers(conn)
        _INITIALIZED_PATHS.add(resolved)

    return open_db(path, db_label="projects.db", foreign_keys=True, initialize=_initialize)


@contextlib.contextmanager
def connect_closing(db_path: Optional[Path] = None):
    """Open a projects DB connection and close it on exit (sqlite3's own context manager only
    commits/rollbacks, so long-lived gateway/dashboard processes would leak fds otherwise)."""
    conn = connect(db_path=db_path)
    try:
        yield conn
    finally:
        with contextlib.suppress(Exception):
            conn.close()


@dataclass
class ProjectFolder:
    path: str
    label: Optional[str] = None
    is_primary: bool = False
    added_at: int = 0

    def to_dict(self) -> dict:
        return {"path": self.path, "label": self.label, "is_primary": bool(self.is_primary), "added_at": self.added_at}


@dataclass
class Project:
    id: str
    slug: str
    name: str
    created_at: int
    description: Optional[str] = None
    icon: Optional[str] = None
    color: Optional[str] = None
    board_slug: Optional[str] = None
    primary_path: Optional[str] = None
    archived: bool = False
    folders: list[ProjectFolder] = field(default_factory=list)
    instructions: Optional[str] = None
    auto_created: bool = False
    manager_name: Optional[str] = None  # its Project Manager's, given once (agent_names)
    aliases: list[str] = field(default_factory=list)  # other names (project_places); not in to_dict

    def to_dict(self) -> dict:
        d = {k: getattr(self, k) for k in ("id", "slug", "name", *_OPTIONAL_ROW_FIELDS)}
        return {**d, "instructions": self.instructions or "", "auto_created": bool(self.auto_created),
                "archived": bool(self.archived), "created_at": self.created_at,
                "folders": [f.to_dict() for f in self.folders]}

    def badge(self) -> dict:
        """The ``{id, name, color}`` a session row carries."""
        return {"id": self.id, "name": self.name, "color": self.color or PALETTE[-1]}


def _load_project(conn: sqlite3.Connection, row: sqlite3.Row) -> Project:
    """Materialize a ``projects`` row together with its folders."""
    keys = row.keys()
    folders = conn.execute(
        "SELECT path, label, is_primary, added_at FROM project_folders WHERE project_id = ? ORDER BY is_primary DESC, added_at ASC",
        (row["id"],),
    ).fetchall()
    aliases = conn.execute("SELECT alias FROM project_aliases WHERE project_id = ? ORDER BY alias", (row["id"],))
    return Project(
        id=row["id"], slug=row["slug"], name=row["name"], created_at=row["created_at"],
        archived=bool(row["archived"]) if "archived" in keys else False,
        auto_created=bool(row["auto_created"]) if "auto_created" in keys else False,
        folders=[ProjectFolder(r["path"], r["label"], bool(r["is_primary"]), r["added_at"]) for r in folders],
        aliases=[r["alias"] for r in aliases],
        **{f: row[f] for f in _OPTIONAL_ROW_FIELDS if f in keys},
    )


def _unique_slug(conn: sqlite3.Connection, candidate: str) -> str:
    """Return ``candidate`` or ``candidate-2``, ``-3`` ... if taken."""
    n, slug = 1, candidate
    while conn.execute("SELECT 1 FROM projects WHERE slug = ?", (slug,)).fetchone() is not None:
        n += 1
        slug = candidate[: 64 - len(f"-{n}")].rstrip("-_") + f"-{n}"
    return slug


def _primary_path_key(path: str) -> str:
    """Comparison key for primary-path dedup (absolute + case/sep-normalized)."""
    return os.path.normcase(_normalize_path(path))


def find_by_primary_path(conn: sqlite3.Connection, path: str, *, include_archived: bool = False) -> Optional[Project]:
    """The first (oldest) project whose primary path matches ``path`` (separator/case normalized so
    equivalent Windows spellings don't slip past the dedup check), else None."""
    key = _primary_path_key(path)
    for proj in list_projects(conn, include_archived=include_archived) if key else ():
        primary = proj.primary_path or next(
            (f.path for f in proj.folders if f.is_primary), proj.folders[0].path if proj.folders else None
        )
        if primary and _primary_path_key(primary) == key:
            return proj
    return None


def create_project(
    conn: sqlite3.Connection, *, name: str, slug: Optional[str] = None, folders: Optional[Iterable[str]] = None,
    primary_path: Optional[str] = None, description: Optional[str] = None, icon: Optional[str] = None,
    color: Optional[str] = None, board_slug: Optional[str] = None, allow_duplicate_path: bool = False,
    instructions: Optional[str] = None, auto_created: bool = False,
) -> str:
    """Create a project and return its id. ``folders`` are normalized to absolute paths; ``primary_path``
    is added to the folder set (if absent) and marked primary, else the first folder becomes primary."""
    name = str(name or "").strip()
    if not name:
        raise ValueError("project name must not be empty")
    slug_candidate = normalize_slug(slug) if slug else _slugify(name)
    pid = "p_" + secrets.token_hex(4)
    now = _now()
    folder_paths = list(dict.fromkeys(p for p in map(_normalize_path, folders or []) if p))
    primary = _normalize_path(primary_path) if primary_path else None
    if primary and primary not in folder_paths:
        folder_paths.insert(0, primary)
    if primary is None and folder_paths:
        primary = folder_paths[0]
    existing = find_by_primary_path(conn, primary) if primary and not allow_duplicate_path else None
    if existing is not None:
        raise ValueError(
            f"folder already belongs to project '{existing.slug}' ({existing.id}); "
            "switch to it instead of creating a duplicate"
        )
    with write_txn(conn):
        # Concurrent first prompts can reach detection before either has a badge.
        # Recheck under the write lock; manual projects retain the normal slug rules.
        if auto_created:
            duplicate = find_by_name(conn, name)
            if duplicate is not None:
                return duplicate.id
        conn.execute(
            "INSERT INTO projects (id, slug, name, description, icon, color, board_slug,  primary_path, created_at, "
            "archived, instructions, auto_created, manager_name) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?)",
            (pid, _unique_slug(conn, slug_candidate), name, description, icon, color,
             normalize_slug(board_slug) if board_slug else None, primary, now, (instructions or "").strip() or None,
             int(bool(auto_created)), agent_names.pick_manager_name(conn)),
        )
        conn.executemany(
            "INSERT INTO project_folders (project_id, path, label, is_primary, added_at) VALUES (?, ?, ?, ?, ?)",
            [(pid, path, None, 1 if path == primary else 0, now) for path in folder_paths],
        )
    return pid


def pick_color(conn: sqlite3.Connection) -> str:
    """The first palette color no project uses; when all are taken, the least used one."""
    used = [str(r["color"] or "").lower() for r in conn.execute("SELECT color FROM projects")]
    return min(PALETTE, key=lambda c: (used.count(c), PALETTE.index(c)))


def find_by_name(conn: sqlite3.Connection, name: str) -> Optional[Project]:
    """The unarchived project whose name, slug or alias matches ``name`` case-insensitively."""
    key = str(name or "").strip().casefold()
    if not key:
        return None
    return next((p for p in list_projects(conn) if key in map(str.casefold, (p.name, p.slug, *p.aliases))), None)


def list_projects(conn: sqlite3.Connection, *, include_archived: bool = False) -> list[Project]:
    sql = "SELECT * FROM projects" + ("" if include_archived else " WHERE archived = 0") + " ORDER BY created_at ASC"
    return [_load_project(conn, r) for r in conn.execute(sql).fetchall()]


def is_active_project_id(home: Path | str, project_id: str) -> bool:
    """Return True iff *project_id* names an unarchived project in ``<home>/projects.db``.

    Read-only: never creates ``projects.db`` when absent, and returns False if missing or unreadable.
    """
    if not isinstance(project_id, str) or not project_id.strip():
        return False
    db_path = Path(home) / "projects.db"
    if not db_path.is_file():
        return False
    uri = f"{db_path.resolve().as_uri()}?mode=ro"
    try:
        conn = sqlite3.connect(uri, uri=True, timeout=2.0)
    except sqlite3.Error:
        return False
    try:
        row = conn.execute("SELECT archived FROM projects WHERE id = ?", (project_id,)).fetchone()
        return row is not None and not bool(row[0])
    except sqlite3.Error:
        return False
    finally:
        conn.close()


def get_project(conn: sqlite3.Connection, id_or_slug: str) -> Optional[Project]:
    """Look up a project by id first, then by slug."""
    row = (
        conn.execute("SELECT * FROM projects WHERE id = ?", (id_or_slug,)).fetchone()
        or conn.execute("SELECT * FROM projects WHERE slug = ?", (str(id_or_slug).lower(),)).fetchone()
    )
    return None if row is None else _load_project(conn, row)


def update_project(
    conn: sqlite3.Connection, project_id: str, *, name: Optional[str] = None, description: Optional[str] = None,
    icon: Optional[str] = None, color: Optional[str] = None, board_slug: Optional[str] = None,
    instructions: Optional[str] = None,
) -> bool:
    """Patch top-level project fields; only provided (non-None) fields change. ``icon``, ``color``,
    ``board_slug`` and ``instructions`` take ``""`` to clear (store NULL); ``None`` leaves the field untouched."""
    if name is not None:
        name = str(name).strip()
        if not name:
            raise ValueError("project name must not be empty")
    if board_slug is not None:
        board_slug = normalize_slug(board_slug) if board_slug.strip() else ""
    # (column, provided value, stored value) — "" clears icon/color/board_slug to NULL.
    fields = [
        (col, given, stored) for col, given, stored in (
            ("name", name, name), ("description", description, description), ("icon", icon, icon or None),
            ("color", color, color or None), ("board_slug", board_slug, board_slug or None),
            ("instructions", instructions, (instructions or "").strip() or None),
        ) if given is not None
    ]
    if not fields:
        return False
    sets = ", ".join(f"{col} = ?" for col, _, _ in fields)
    return _execute_rowcount(conn, f"UPDATE projects SET {sets} WHERE id = ?", [f[2] for f in fields] + [project_id]) > 0


def _execute_rowcount(conn: sqlite3.Connection, sql: str, params) -> int:
    """Run one write statement in its own txn and return the affected row count."""
    with write_txn(conn):
        cur = conn.execute(sql, params)
    return cur.rowcount


def add_folder(conn: sqlite3.Connection, project_id: str, path: str, *, label: Optional[str] = None, is_primary: bool = False) -> str:
    """Add a folder to a project. Returns the normalized path."""
    norm = _normalize_path(path)
    if not norm:
        raise ValueError("folder path must not be empty")
    if get_project(conn, project_id) is None:
        raise ValueError(f"no such project: {project_id}")
    with write_txn(conn):
        conn.execute(
            "INSERT OR IGNORE INTO project_folders (project_id, path, label, is_primary, added_at) VALUES (?, ?, ?, 0, ?)",
            (project_id, norm, label, _now()),
        )
        if label is not None:
            conn.execute("UPDATE project_folders SET label = ? WHERE project_id = ? AND path = ?", (label, project_id, norm))
        # An explicit primary, or the first folder of an empty project, becomes primary.
        if is_primary or conn.execute(
            "SELECT 1 FROM project_folders WHERE project_id = ? AND is_primary = 1", (project_id,)
        ).fetchone() is None:
            _set_primary_locked(conn, project_id, norm)
    return norm


def remove_folder(conn: sqlite3.Connection, project_id: str, path: str) -> bool:
    """Remove a folder from a project. Repoints primary if it was primary."""
    norm = _normalize_path(path)
    with write_txn(conn):
        was_primary = conn.execute(
            "SELECT is_primary FROM project_folders WHERE project_id = ? AND path = ?", (project_id, norm)
        ).fetchone()
        cur = conn.execute("DELETE FROM project_folders WHERE project_id = ? AND path = ?", (project_id, norm))
        if was_primary is not None and was_primary["is_primary"]:
            nxt = conn.execute(
                "SELECT path FROM project_folders WHERE project_id = ? ORDER BY added_at ASC LIMIT 1", (project_id,)
            ).fetchone()
            if nxt and nxt["path"]:
                _set_primary_locked(conn, project_id, nxt["path"])
            else:
                conn.execute("UPDATE projects SET primary_path = NULL WHERE id = ?", (project_id,))
    return cur.rowcount > 0


def _set_primary_locked(conn: sqlite3.Connection, project_id: str, path: str) -> None:
    """Set the primary folder (caller already holds a write txn)."""
    conn.execute("UPDATE project_folders SET is_primary = 0 WHERE project_id = ?", (project_id,))
    conn.execute("UPDATE project_folders SET is_primary = 1 WHERE project_id = ? AND path = ?", (project_id, path))
    conn.execute("UPDATE projects SET primary_path = ? WHERE id = ?", (path, project_id))


def set_primary(conn: sqlite3.Connection, project_id: str, path: str) -> bool:
    norm = _normalize_path(path)
    with write_txn(conn):
        if conn.execute("SELECT 1 FROM project_folders WHERE project_id = ? AND path = ?", (project_id, norm)).fetchone() is None:
            return False
        _set_primary_locked(conn, project_id, norm)
    return True


def archive_project(conn: sqlite3.Connection, project_id: str) -> bool:
    return _execute_rowcount(conn, "UPDATE projects SET archived = 1 WHERE id = ?", (project_id,)) > 0


def restore_project(conn: sqlite3.Connection, project_id: str) -> bool:
    return _execute_rowcount(conn, "UPDATE projects SET archived = 0 WHERE id = ?", (project_id,)) > 0


def delete_project(conn: sqlite3.Connection, project_id: str) -> bool:
    """Hard-delete a project and its folders (cascade)."""
    return _execute_rowcount(conn, "DELETE FROM projects WHERE id = ?", (project_id,)) > 0


# --- Active-project pointer + discovery policy (project_meta KV) --------------

def _upsert_meta_locked(conn: sqlite3.Connection, key: str, value: str) -> None:
    """Upsert a project_meta row (caller already holds a write txn)."""
    conn.execute(
        "INSERT INTO project_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, value),
    )


def _get_meta(conn: sqlite3.Connection, key: str) -> Optional[str]:
    row = conn.execute("SELECT value FROM project_meta WHERE key = ?", (key,)).fetchone()
    return row["value"] if row else None


def set_active(conn: sqlite3.Connection, project_id: Optional[str]) -> None:
    """Set (or clear, when ``None``) the active project pointer."""
    with write_txn(conn):
        if project_id is None:
            conn.execute("DELETE FROM project_meta WHERE key = ?", (_ACTIVE_META_KEY,))
        else:
            _upsert_meta_locked(conn, _ACTIVE_META_KEY, project_id)


def get_active_id(conn: sqlite3.Connection) -> Optional[str]:
    return _get_meta(conn, _ACTIVE_META_KEY)


def get_discovery_policy_key(conn: sqlite3.Connection) -> Optional[str]:
    return _get_meta(conn, _DISCOVERY_POLICY_META_KEY)


def _clear_repos_locked(conn: sqlite3.Connection, clear: bool, policy_key: Optional[str]) -> None:
    """Optionally wipe the scan cache, then record the policy key when given (caller holds a write txn)."""
    if clear:
        conn.execute("DELETE FROM discovered_repos")
    if policy_key is not None:
        _upsert_meta_locked(conn, _DISCOVERY_POLICY_META_KEY, policy_key)


def reconcile_discovered_repos_policy(conn: sqlite3.Connection, policy_key: str, *, preserve_unversioned: bool = False) -> bool:
    """Clear cached scan rows when their discovery policy changes; pre-policy rows are retained only
    for the backward-compatible default policy. Returns whether rows were cleared."""
    current = get_discovery_policy_key(conn)
    if current == policy_key:
        return False
    cleared = current is not None or not preserve_unversioned
    with write_txn(conn):
        _clear_repos_locked(conn, cleared, policy_key)
    return cleared


def clear_discovered_repos(conn: sqlite3.Connection, *, policy_key: Optional[str] = None) -> None:
    with write_txn(conn):
        _clear_repos_locked(conn, True, policy_key)


class DiscoveryPolicyChanged(RuntimeError):
    """The discovery cache was reconciled to another policy while a scan for this one ran."""


def record_discovered_repos(
    conn: sqlite3.Connection, repos: Iterable[tuple[str, Optional[str]]], *, replace: bool = False,
    policy_key: Optional[str] = None, only_if_current_policy: bool = False,
) -> int:
    """Persist scanned ``(root, label)`` repo roots (normalized; label falls back to basename) and
    return the row count. ``replace`` = authoritative fresh scan: stale rows are deleted first so old
    eval/worktree noise doesn't live forever. ``only_if_current_policy``: the rows come from a scan
    of ``policy_key``, so raise :class:`DiscoveryPolicyChanged` and write nothing when the cache was
    reconciled to another policy meanwhile (checked inside the write transaction)."""
    now = _now()
    rows = [
        (norm, label or os.path.basename(norm) or norm, now)
        for norm, label in ((_normalize_path(root), label) for root, label in repos) if norm
    ]
    with write_txn(conn):
        if only_if_current_policy and get_discovery_policy_key(conn) not in (None, policy_key):
            raise DiscoveryPolicyChanged(policy_key)
        if replace:
            conn.execute("DELETE FROM discovered_repos")
        if rows:
            conn.executemany(
                "INSERT INTO discovered_repos (root, label, last_seen) VALUES (?, ?, ?) "
                "ON CONFLICT(root) DO UPDATE SET label = excluded.label, last_seen = excluded.last_seen",
                rows,
            )
        _clear_repos_locked(conn, False, policy_key)
    return len(rows)


def list_discovered_repos(conn: sqlite3.Connection) -> list[dict]:
    """All cached discovered repo roots, most-recently-seen first."""
    return [dict(r) for r in conn.execute("SELECT root, label, last_seen FROM discovered_repos ORDER BY last_seen DESC").fetchall()]


def _checkout_main_root(path: str) -> Optional[str]:
    """The main worktree root of the git checkout containing ``path`` when it is a *linked* worktree
    (``.git`` is a file naming ``<common>/worktrees/<name>``); ``None`` otherwise. Pure file reads, no
    ``git`` subprocess, so it stays cheap on the session-list hot path."""
    cur = os.path.realpath(path)
    while True:
        dot_git = os.path.join(cur, ".git")
        if os.path.isfile(dot_git):
            try:
                with open(dot_git, encoding="utf-8-sig", errors="replace") as fh:
                    first = fh.readline().strip()
                if not first.startswith("gitdir:"):
                    return None
                gitdir = first[len("gitdir:"):].strip()
                gitdir = os.path.normpath(gitdir if os.path.isabs(gitdir) else os.path.join(cur, gitdir))
                with open(os.path.join(gitdir, "commondir"), encoding="utf-8-sig") as fh:
                    common = fh.read().strip()
            except OSError:
                return None
            common = os.path.normpath(common if os.path.isabs(common) else os.path.join(gitdir, common))
            return os.path.dirname(common) if os.path.basename(common) == ".git" else common
        if os.path.isdir(dot_git):
            return None
        parent = os.path.dirname(cur)
        if parent == cur:
            return None
        cur = parent


def project_for_path(conn: sqlite3.Connection, path: str, *, include_archived: bool = False) -> Optional[Project]:
    """Return the project owning ``path``: a folder owns it when equal or an ancestor, and the longest
    folder wins so nested projects resolve to the innermost one. Symlinked spellings match, and a path
    inside a linked ``git worktree`` checkout resolves to the project owning the repo's main worktree
    (consulted only when no folder owns the path itself)."""
    if not str(path or "").strip():
        return None
    target = _normalize_path(path)
    sql = "SELECT pf.project_id AS pid, pf.path AS folder FROM project_folders pf JOIN projects p ON p.id = pf.project_id"
    if not include_archived:
        sql += " WHERE p.archived = 0"
    folders = conn.execute(sql).fetchall()

    def owner_of(candidates: list[str]) -> Optional[str]:
        best: Optional[tuple[int, str]] = None
        for row in folders:
            for folder in {os.path.normcase(row["folder"]), os.path.normcase(os.path.realpath(row["folder"]))}:
                stem = folder.rstrip("/\\")
                if any(c == folder or c.startswith(stem + os.sep) or c.startswith(stem + "/") for c in candidates):
                    if best is None or len(folder) > best[0]:
                        best = (len(folder), row["pid"])
        return best[1] if best else None

    pid = owner_of([os.path.normcase(target), os.path.normcase(os.path.realpath(target))])
    if pid is None:
        main_root = _checkout_main_root(target)
        if main_root:
            pid = owner_of([os.path.normcase(main_root), os.path.normcase(os.path.realpath(main_root))])
    return get_project(conn, pid) if pid else None


def branch_name_for(project: Project, task_id: str, *, title: str = "") -> str:
    """Deterministic ``<project-slug>/<task-id>[-<title-slug>]`` branch name for a project-linked kanban
    task (stable and human-meaningful, replacing the random ``wt/<task-id>`` fallback)."""
    base = f"{project.slug or _slugify(project.name)}/{task_id}"
    tslug = _BRANCH_SAFE_RE.sub("-", str(title).strip().lower()).strip("-")[:40].strip("-") if title else ""
    return f"{base}-{tslug}" if tslug else base
