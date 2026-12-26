"""Make WAL commits durable without holding the writer mutex across the disk flush.

``synchronous=FULL`` runs one ``fsync`` of the WAL inside every ``COMMIT``. The store's writers share one
connection behind one mutex, so on a disk that needs 30 ms per flush the whole process commits about 11 times a
second and every other writer queues. Here the connection commits with ``synchronous=NORMAL`` (the WAL append
only), the mutex is released, and the writer then waits for a flush that covers its commit. One flush covers every
commit made before it started, so waiting writers share it.

A write that returned is on disk, as under FULL. Two things differ: another reader can see a commit a moment before
it is durable, and a write whose flush failed is reported as an I/O error although its rows are visible, so its
settlement is unknown (``_execute_write`` never replays it).

Checkpoints flush too, so they run here on a connection of their own, beside the writers.
"""

from __future__ import annotations

import os
import sqlite3
import sys
import threading
from typing import Optional

from persistence.sqlite._state.dbfile import _connect_tracked_db
from sqlite_support import is_sqlite_wal_reset_vulnerable

_FULL, _NORMAL = 2, 1


class GroupFlush:
    """Shared WAL flushes and off-mutex checkpoints for one writer connection."""

    def __init__(self, db_path: os.PathLike | str) -> None:
        self._db_path = os.fspath(db_path)
        self._wal_path = self._db_path + "-wal"
        self._cond = threading.Condition(threading.Lock())
        self._committed = self._settled = 0
        self._failed: list[tuple[int, int, OSError]] = []  # (after, through, why) of each failed flush
        self._flushing = False
        self._suspect = False  # a flush failed: the WAL alone no longer proves a commit durable
        self._linked_inode: Optional[tuple[int, int]] = None  # the WAL whose directory entry is on disk
        self._checkpoint_lock = threading.Lock()
        self._checkpoint_conn: Optional[sqlite3.Connection] = None
        self._closed = False

    def committed(self) -> int:
        """Ticket for a commit that just landed. Call while still holding the writer mutex."""
        with self._cond:
            self._committed += 1
            return self._committed

    def wait(self, ticket: int) -> None:
        """Return once *ticket*'s commit is on disk; raise ``disk I/O error`` when the flush covering it failed."""
        with self._cond:
            while self._settled < ticket and self._flushing:
                self._cond.wait()
            if self._settled >= ticket:
                self._raise_if_failed(ticket)
                return
            self._flushing = True
            after, target = self._settled, self._committed
        failure: Optional[OSError] = OSError("flush interrupted")
        try:
            self._flush()
            failure = None
        except OSError as exc:
            failure = exc
        finally:
            with self._cond:
                self._flushing = False
                self._settled = target
                self._suspect = failure is not None
                if failure is not None:
                    self._failed.append((after, target, failure))
                self._cond.notify_all()
        with self._cond:
            self._raise_if_failed(ticket)

    def _raise_if_failed(self, ticket: int) -> None:
        for after, through, why in self._failed:
            if after < ticket <= through:
                raise sqlite3.OperationalError(f"disk I/O error (WAL flush: {why})") from why

    def _flush(self) -> None:
        if self._suspect:
            # The kernel reports a lost page once, so another fsync of the same WAL could succeed with a hole
            # in it, and recovery stops at the hole. Only copying every frame into state.db settles it.
            self._copy_whole_wal()
            return
        # Opening and closing the WAL is safe: SQLite keeps its POSIX locks on state.db and -shm, never on -wal.
        try:
            fd = os.open(self._wal_path, os.O_RDONLY | os.O_CLOEXEC)
        except FileNotFoundError:
            return  # the last close checkpointed the WAL into state.db, flushed it, and removed the file
        try:
            os.fdatasync(fd)
            stat = os.fstat(fd)
        finally:
            os.close(fd)
        inode = (stat.st_dev, stat.st_ino)
        if inode != self._linked_inode:  # a new WAL also needs its directory entry on disk
            directory = os.open(os.path.dirname(self._wal_path) or ".", os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
            self._linked_inode = inode

    def _copy_whole_wal(self) -> None:
        try:
            with self._checkpoint_lock:
                busy, frames, copied = self._checkpoint_locked()
        except sqlite3.Error as exc:
            raise OSError(f"checkpoint after a failed flush: {exc}") from exc
        if busy or copied < frames:
            raise OSError(f"checkpoint after a failed flush copied {copied} of {frames} frames")

    def checkpoint(self) -> Optional[tuple[int, int, int]]:
        """One PASSIVE checkpoint beside the writers: ``(busy, frames, copied)``, or None while another runs."""
        if not self._checkpoint_lock.acquire(blocking=False):
            return None
        try:
            return None if self._closed else self._checkpoint_locked()
        finally:
            self._checkpoint_lock.release()

    def _checkpoint_locked(self) -> tuple[int, int, int]:
        if self._closed:
            raise sqlite3.ProgrammingError(f"the checkpoint connection for {self._db_path} is closed")
        if self._checkpoint_conn is None:
            self._checkpoint_conn = _connect_tracked_db(
                self._db_path, check_same_thread=False, timeout=1.0, isolation_level=None)
        busy, frames, copied = self._checkpoint_conn.execute("PRAGMA wal_checkpoint(PASSIVE)").fetchone()
        return busy, frames, copied

    def close(self) -> None:
        """Close the checkpoint connection. Call before the writer's own close, which must stay the last one."""
        with self._checkpoint_lock:
            self._closed = True
            conn, self._checkpoint_conn = self._checkpoint_conn, None
            if conn is not None:
                conn.close()


def attach(conn: sqlite3.Connection, db_path: os.PathLike | str, *, wal_active: bool) -> Optional[GroupFlush]:
    """Move *conn*'s commit flush (and its automatic checkpoint) out of ``COMMIT``; None leaves it unchanged.

    Linux and WAL only: Darwin's ``fsync`` does not order writes, so FULL stays there. A SQLite with the WAL-reset
    bug must not checkpoint on a second connection beside a writer. Any configured level other than FULL is the
    operator's own choice and is kept."""
    if not wal_active or not sys.platform.startswith("linux") or is_sqlite_wal_reset_vulnerable():
        return None
    if conn.execute("PRAGMA synchronous").fetchone()[0] != _FULL:
        return None
    conn.execute(f"PRAGMA synchronous={_NORMAL}")
    conn.execute("PRAGMA wal_autocheckpoint=0")
    return GroupFlush(db_path)
