"""Typed, per-profile resource ledger and cleanup audit."""

from __future__ import annotations

import hashlib
import json
import logging
import os
import re
import sqlite3
import stat
import sys
import threading
import time
from collections import deque
from collections.abc import Callable
from contextlib import closing, contextmanager
from dataclasses import asdict, dataclass, field
from pathlib import Path

from agent.janitor.policy import Entry, Kind
from hermes_constants import assert_named_profile_home_live, get_hermes_home
from hermes_dir_acl import make_user_dir
from tools.skill_usage import LockBusy, skill_file_lock

logger = logging.getLogger(__name__)

_SCHEMA = """
CREATE TABLE IF NOT EXISTS resources (
    path TEXT PRIMARY KEY, kind TEXT NOT NULL, session TEXT NOT NULL, purpose TEXT NOT NULL,
    created REAL NOT NULL, last_used REAL NOT NULL, device INTEGER NOT NULL, inode INTEGER NOT NULL,
    repo TEXT, branch TEXT, worktree TEXT, fingerprint TEXT, owner TEXT, adopted_root TEXT
);
CREATE INDEX IF NOT EXISTS resource_worktree ON resources(worktree);
CREATE TABLE IF NOT EXISTS audit (
    id INTEGER PRIMARY KEY, at REAL NOT NULL, kind TEXT NOT NULL, path TEXT NOT NULL,
    session TEXT NOT NULL, reason TEXT NOT NULL, bytes_freed INTEGER NOT NULL,
    outcome TEXT NOT NULL DEFAULT 'pending', repo TEXT, branch TEXT, head TEXT
);
CREATE TABLE IF NOT EXISTS sandbox_logs (
    process TEXT PRIMARY KEY, path TEXT NOT NULL, session TEXT NOT NULL, backend TEXT NOT NULL,
    purpose TEXT NOT NULL, created REAL NOT NULL, last_used REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
"""


@dataclass(frozen=True)
class SandboxLog:
    process: str
    path: str
    session: str
    backend: str
    purpose: str
    created: float
    last_used: float


@dataclass(frozen=True)
class Snapshot:
    device: int
    inode: int
    # Age evidence only: it counts access times, so merely reading a file (as Git does while checking it)
    # moves it. ``fingerprint`` says whether the resource changed.
    modified: float = field(compare=False)
    bytes: int
    fingerprint: str


def canonical(path: Path) -> Path:
    return Path(os.path.abspath(path.expanduser()))


def safe_stat(path: Path) -> os.stat_result:
    if path.resolve(strict=True) != path or path == path.parent or path.is_mount():
        raise OSError("path is a symlink, mount, or filesystem root")
    return path.lstat()


def _mounts_within(path: Path) -> set[Path]:
    if not sys.platform.startswith("linux"):
        return set()
    # is_mount() misses same-device bind mounts. mountinfo is scoped to this
    # process and encodes whitespace and backslashes in octal.
    points = set()
    mountinfo = Path("/proc/self/mountinfo").read_text(encoding="utf-8-sig", errors="surrogateescape")
    for line in mountinfo.splitlines():
        parts = line.split()
        if len(parts) < 7:
            raise OSError("mount table could not be verified")
        target = Path(re.sub(r"\\([0-7]{3})", lambda match: chr(int(match[1], 8)), parts[4]))
        if target.is_relative_to(path):
            points.add(target)
    return points


def snapshot(path: Path, *, linked_worktree: bool = False,
             visit: Callable[[Path, os.stat_result], None] | None = None) -> Snapshot:
    root = safe_stat(path)
    if _mounts_within(path):
        raise OSError("resource contains a mount")
    digest = hashlib.sha256()
    size, modified = 0, 0.0
    pending = [path]
    while pending:
        child = pending.pop()
        info = child.lstat()
        if visit is not None:
            visit(child, info)
        if info.st_dev != root.st_dev:
            raise OSError("resource crosses a filesystem boundary")
        relative = child.relative_to(path)
        child_mount = not sys.platform.startswith("linux") and stat.S_ISDIR(info.st_mode) and child.is_mount()
        if child != path and (child.name == ".git" or child_mount):
            # The root .git pointer in a linked worktree is a regular file.
            if not (linked_worktree and relative.parts == (".git",) and stat.S_ISREG(info.st_mode)):
                raise OSError("resource contains a nested repository or mount")
        if not (stat.S_ISREG(info.st_mode) or stat.S_ISDIR(info.st_mode) or stat.S_ISLNK(info.st_mode)):
            raise OSError("resource contains a special file")
        digest.update(os.fsencode(str(relative)) + b"\0")
        digest.update(repr((info.st_mode, info.st_dev, info.st_ino, info.st_size,
                            info.st_mtime_ns, info.st_ctime_ns)).encode("ascii"))
        last_read = info.st_atime if stat.S_ISREG(info.st_mode) and not linked_worktree else 0
        modified = max(modified, info.st_mtime, info.st_ctime, last_read)
        if info.st_nlink == 1 or stat.S_ISDIR(info.st_mode):
            size += getattr(info, "st_blocks", (info.st_size + 511) // 512) * 512
        if stat.S_ISDIR(info.st_mode):
            pending.extend(sorted(child.iterdir(), reverse=True))
    return Snapshot(root.st_dev, root.st_ino, modified, size, digest.hexdigest())


class Ledger:
    def __init__(self, home: Path | None = None):
        self.root = (home if home is not None else get_hermes_home()).absolute() / "cleanup"
        self.path = self.root / "ledger.sqlite3"

    @contextmanager
    def locked(self, *, wait: bool = True):
        assert_named_profile_home_live(self.root)
        make_user_dir(self.root, mode=0o700, parents=True, exist_ok=True)
        with skill_file_lock(self.root / "ledger.guard", wait=wait):
            yield

    def write_soon(self, write: Callable[[sqlite3.Connection], None]) -> bool:
        """Run ``write`` now, or hand it to a background thread when a cleanup pass holds the ledger.

        A pass keeps the guard for minutes, and producers call this while holding locks the gateway's
        event loop needs, so they must never wait for it. Returns whether the write already ran. A
        process that exits first loses its queued writes, which only leaves those paths uncleaned.
        """
        global _backlog_running
        with _backlog_lock:
            if not _backlog_running:
                try:
                    with self.locked(wait=False), self.connect(write=True) as db:
                        write(db)
                    return True
                except LockBusy:
                    threading.Thread(target=_drain_backlog, name="cleanup-ledger", daemon=True).start()
                    _backlog_running = True
            _backlog.append((self, write))
        return False

    @contextmanager
    def connect(self, *, write: bool = False):
        if not write and not self.path.exists():
            yield None
            return
        if write:
            assert_named_profile_home_live(self.root)
            make_user_dir(self.root, mode=0o700, parents=True, exist_ok=True)
        if self.path.is_symlink() or self.root.is_symlink():
            raise OSError("cleanup ledger path is a symlink")
        uri = self.path.as_uri() + ("?mode=rwc" if write else "?mode=ro")
        with closing(sqlite3.connect(uri, uri=True, timeout=2)) as connection, connection:
            connection.row_factory = sqlite3.Row
            if write:
                connection.executescript(_SCHEMA)
                columns = {row[1] for row in connection.execute("PRAGMA table_info(audit)")}
                if "outcome" not in columns:
                    connection.execute("ALTER TABLE audit ADD COLUMN outcome TEXT NOT NULL DEFAULT 'removed'")
                for name in ("repo", "branch", "head"):
                    if name not in columns:
                        connection.execute(f"ALTER TABLE audit ADD COLUMN {name} TEXT")
                if not any(row[1] == "adopted_root" for row in connection.execute("PRAGMA table_info(resources)")):
                    connection.execute("ALTER TABLE resources ADD COLUMN adopted_root TEXT")
            yield connection

    @staticmethod
    def entry(row: sqlite3.Row) -> Entry:
        fields = dict(row)
        for key in ("path", "repo", "worktree", "adopted_root"):
            fields.setdefault(key, None)
            if fields[key] is not None:
                fields[key] = Path(fields[key])
        fields["kind"] = Kind(fields["kind"])
        fields["owner"] = json.loads(fields["owner"]) if fields["owner"] else None
        return Entry(**fields)

    def entries(self, connection) -> list[Entry]:
        if connection is None:
            return []
        return [self.entry(row) for row in connection.execute("SELECT * FROM resources ORDER BY path")]

    def get(self, connection, path: Path) -> Entry | None:
        if connection is None:
            return None
        row = connection.execute("SELECT * FROM resources WHERE path = ?", (str(path),)).fetchone()
        return self.entry(row) if row else None

    def record(self, path: Path, kind: Kind, session: str, purpose: str, *,
               repo: Path | None = None, branch: str | None = None, worktree: Path | None = None,
               owner: dict | None = None, previous: Entry | None = None,
               expected: tuple[int, int] | None = None) -> None:
        path = canonical(path)
        # Identity and fingerprint describe the path as created. Taken when a queued write finally
        # runs, they would vouch for edits made since and let cleanup delete them.
        info = safe_stat(path)
        if expected is not None and expected != (info.st_dev, info.st_ino):
            return
        fingerprint = None
        if kind not in (Kind.WORKTREE, Kind.LOG):
            try:
                fingerprint = snapshot(path).fingerprint
            except (OSError, RuntimeError):
                # Preserve provenance even when the contents cannot be safely removed.
                pass
        now = time.time()
        entry = Entry(path, kind, previous.session if previous else session, purpose,
                      previous.created if previous else now, now, info.st_dev, info.st_ino,
                      repo.resolve() if repo else None, branch,
                      canonical(worktree) if worktree else None, fingerprint, owner)

        def write(db) -> None:
            if previous is not None:
                db.execute("DELETE FROM resources WHERE path = ? AND device = ? AND inode = ?",
                           (str(previous.path), previous.device, previous.inode))
            self.put(db, entry)

        self.write_soon(write)

    @staticmethod
    def put(connection, entry: Entry) -> None:
        fields = asdict(entry)
        for key in ("path", "repo", "worktree", "adopted_root"):
            if fields[key] is not None:
                fields[key] = str(fields[key])
        fields["owner"] = json.dumps(entry.owner) if entry.owner else None
        connection.execute(
            """INSERT OR REPLACE INTO resources
            (path, kind, session, purpose, created, last_used, device, inode,
             repo, branch, worktree, fingerprint, owner, adopted_root)
            VALUES (:path, :kind, :session, :purpose, :created, :last_used, :device, :inode,
                    :repo, :branch, :worktree, :fingerprint, :owner, :adopted_root)""", fields,
        )

    def touch(self, path: Path) -> None:
        sig = _ledger_file_sig(self.path)
        if sig is None:
            return
        path = canonical(path)
        paths = [str(p) for p in (path, *path.parents)]
        cache_key = str(self.path)
        cached = _TRACKED_PATHS_CACHE.get(cache_key)
        if cached is not None and cached[0] == sig:
            if not any(item in cached[1] for item in paths):
                return
        now, tracked = time.time(), frozenset()

        def write(db) -> None:
            nonlocal tracked
            tracked = frozenset(row[0] for row in db.execute("SELECT path FROM resources"))
            db.executemany("UPDATE resources SET last_used = ? WHERE path = ?",
                           [(now, item) for item in paths if item in tracked])

        if not self.write_soon(write):
            return
        new_sig = _ledger_file_sig(self.path)
        if new_sig is not None:
            _TRACKED_PATHS_CACHE[cache_key] = (new_sig, tracked)

    @staticmethod
    def begin_removal(connection, at: float, kind: str, path: str, session: str,
                      reason: str, estimate: int, *,
                      repo: Path | None = None, branch: str | None = None, head: str | None = None) -> int:
        cursor = connection.execute(
            """INSERT INTO audit (at, kind, path, session, reason, bytes_freed, repo, branch, head)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)""",
            (at, kind, path, session, reason, estimate, str(repo) if repo else None, branch, head),
        )
        connection.commit()
        return cursor.lastrowid

    @staticmethod
    def finish_removal(connection, audit_id: int, outcome: str, *,
                       resource: str | None = None, reason: str | None = None) -> None:
        connection.execute(
            """UPDATE audit SET outcome = ?, reason = coalesce(?, reason),
            bytes_freed = CASE WHEN ? = 'removed' THEN bytes_freed ELSE 0 END WHERE id = ?""",
            (outcome, reason, outcome, audit_id),
        )
        if resource is not None:
            connection.execute("DELETE FROM resources WHERE path = ?", (resource,))
        connection.commit()

    @staticmethod
    def settle_interrupted_removals(connection) -> None:
        rows = connection.execute("SELECT id, path, kind, reason FROM audit WHERE outcome = 'pending'").fetchall()
        for row in rows:
            missing = not os.path.lexists(row["path"])
            # Git might have removed the checkout before being interrupted while
            # removing its admin directory. Let the missing-metadata pass check.
            resource = row["path"] if missing and row["kind"] not in ("git metadata", Kind.WORKTREE) else None
            Ledger.finish_removal(connection, row["id"], "removed" if missing else "interrupted",
                                  resource=resource, reason=f"{row['reason']}. Removal interrupted before acknowledgement")

    def audit(self) -> list[dict]:
        with self.connect() as db:
            if db is None:
                return []
            # Read-only access also supports ledgers that have yet to be migrated by a writer.
            return [{"outcome": "removed", **{key: value for key, value in dict(row).items() if key != "id"}}
                    for row in db.execute("SELECT * FROM audit ORDER BY id DESC LIMIT 100")]

    @staticmethod
    def state(connection, key: str):
        if connection is None:
            return None
        row = connection.execute("SELECT value FROM state WHERE key = ?", (key,)).fetchone()
        return json.loads(row[0]) if row else None

    @staticmethod
    def set_state(connection, key: str, value) -> None:
        connection.execute("INSERT OR REPLACE INTO state VALUES (?, ?)", (key, json.dumps(value)))


# Writes that arrived during a cleanup pass, in order. One thread drains them, then exits.
_backlog: deque[tuple[Ledger, Callable[[sqlite3.Connection], None]]] = deque()
_backlog_lock = threading.Lock()
_backlog_running = False


def _drain_backlog() -> None:
    global _backlog_running
    while True:
        with _backlog_lock:
            if not _backlog:
                _backlog_running = False
                return
            ledger, write = _backlog.popleft()
        try:
            with ledger.locked(), ledger.connect(write=True) as db:
                write(db)
        except Exception:  # one bad write must not strand the rest of the queue
            logger.debug("Queued cleanup ledger write failed for %s", ledger.path, exc_info=True)


_TRACKED_PATHS_CACHE: dict[str, tuple[tuple[int, int, int, int], frozenset[str]]] = {}


def _ledger_file_sig(db_path: Path) -> tuple[int, int, int, int] | None:
    """Stat signature covering both the main DB and its WAL file so any write invalidates."""
    try:
        st = db_path.stat()
    except OSError:
        return None
    wal_mtime = wal_size = 0
    try:
        wst = Path(f"{db_path}-wal").stat()
        wal_mtime, wal_size = wst.st_mtime_ns, wst.st_size
    except OSError:
        pass
    return (st.st_mtime_ns, st.st_size, wal_mtime, wal_size)


def record_created(path: Path, kind: Kind, session: str, purpose: str, **details) -> None:
    """Fail closed on provenance errors without breaking the producing operation."""
    try:
        Ledger().record(path, kind, session, purpose, **details)
    except (OSError, RuntimeError, ValueError, sqlite3.Error):
        logger.debug("Could not record cleanup provenance for %s", path, exc_info=True)


def record_sandbox_log(log: SandboxLog) -> None:
    """Sandbox paths are never candidates for host filesystem operations."""
    try:
        Ledger().write_soon(lambda db: db.execute(
            """INSERT INTO sandbox_logs VALUES (:process, :path, :session, :backend, :purpose, :created, :last_used)
            ON CONFLICT(process) DO UPDATE SET last_used = excluded.last_used""",
            asdict(log),
        ))
    except (OSError, RuntimeError, ValueError, sqlite3.Error):
        logger.debug("Could not record sandbox log provenance", exc_info=True)


def owned_entry(path: Path) -> Entry | None:
    try:
        ledger = Ledger()
        with ledger.connect() as db:
            entry = ledger.get(db, canonical(path))
        if entry is not None:
            info = safe_stat(entry.path)
            if (info.st_dev, info.st_ino) == (entry.device, entry.inode):
                return entry
    except (OSError, RuntimeError, ValueError, sqlite3.Error):
        logger.debug("Could not verify cleanup provenance for %s", path, exc_info=True)
    return None


def record_log_rotation(entry: Entry | None, new: Path) -> None:
    if entry is not None and entry.kind in (Kind.LOG, Kind.ROTATED_LOG):
        record_created(new, Kind.ROTATED_LOG, entry.session, "rotated background process log",
                       previous=entry, expected=(entry.device, entry.inode))


def touch(path: Path) -> None:
    try:
        Ledger().touch(path)
    except (OSError, RuntimeError, ValueError, sqlite3.Error):
        logger.debug("Cleanup last-used update failed for %s", path, exc_info=True)
