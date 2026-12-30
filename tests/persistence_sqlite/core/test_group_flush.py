"""Writers share WAL flushes and never hold the writer mutex across one."""

import errno
import logging
import os
import sqlite3
import threading
import time

import pytest

from persistence.sqlite._holder import StoreHolder
from sqlite_support import is_sqlite_wal_reset_vulnerable

pytestmark = [
    pytest.mark.platforms("linux"),
    pytest.mark.skipif(is_sqlite_wal_reset_vulnerable(), reason="this SQLite keeps the flush inside COMMIT"),
]

_WAIT_S = 10.0


@pytest.fixture()
def db(tmp_path):
    holder = StoreHolder(tmp_path / "state.db")
    yield holder
    holder.close()


class GatedFlush:
    """Stands in for ``os.fdatasync``: holds each flush until released, or fails it."""

    def __init__(self, monkeypatch):
        self.calls = 0
        self.started, self.release = threading.Event(), threading.Event()
        self.error = None
        self._real = os.fdatasync
        monkeypatch.setattr(os, "fdatasync", self)

    def __call__(self, fd):
        self.calls += 1
        self.started.set()
        assert self.release.wait(_WAIT_S)
        if self.error is not None:
            error, self.error = self.error, None
            raise error
        self._real(fd)


def _in_thread(target):
    thread = threading.Thread(target=target, daemon=True)
    thread.start()
    return thread


def _value(db, key):
    with sqlite3.connect(db.db_path) as conn:
        row = conn.execute("SELECT value FROM state_meta WHERE key = ?", (key,)).fetchone()
    return row and row[0]


def _until(condition):
    deadline = time.monotonic() + _WAIT_S
    while not condition():
        assert time.monotonic() < deadline
        time.sleep(0.005)


def test_a_flush_in_progress_does_not_block_other_writers(db, monkeypatch):
    flush = GatedFlush(monkeypatch)
    first = _in_thread(lambda: db.set_meta("first", "1"))
    assert flush.started.wait(_WAIT_S), "the commit's flush ran inside COMMIT, under the writer mutex"
    second = _in_thread(lambda: db.set_meta("second", "1"))
    _until(lambda: _value(db, "second") == "1")
    assert first.is_alive() and second.is_alive(), "a write returned before its commit was on disk"
    flush.release.set()
    first.join(_WAIT_S)
    second.join(_WAIT_S)
    assert not first.is_alive() and not second.is_alive()


def test_waiting_writers_share_one_flush(db, monkeypatch):
    flush = GatedFlush(monkeypatch)
    threads = [_in_thread(lambda: db.set_meta("k0", "1"))]
    assert flush.started.wait(_WAIT_S)
    threads += [_in_thread(lambda i=i: db.set_meta(f"k{i}", "1")) for i in range(1, 20)]
    _until(lambda: all(_value(db, f"k{i}") == "1" for i in range(1, 20)))
    flush.release.set()
    for thread in threads:
        thread.join(_WAIT_S)
    assert flush.calls == 2


def test_a_failed_flush_fails_the_write_without_replaying_it(db, monkeypatch):
    flush = GatedFlush(monkeypatch)
    flush.release.set()
    flush.error = OSError(errno.EIO, "lost page")
    runs = []

    def write(conn):
        runs.append(1)
        conn.execute("INSERT INTO state_meta (key, value) VALUES ('k', '1')")

    with pytest.raises(sqlite3.OperationalError, match="disk I/O error"):
        db._execute_write(write)
    assert runs == [1]


def test_after_a_failed_flush_the_next_write_settles_through_a_checkpoint(db, monkeypatch):
    flush = GatedFlush(monkeypatch)
    flush.release.set()
    flush.error = OSError(errno.EIO, "lost page")
    with pytest.raises(sqlite3.OperationalError):
        db.set_meta("lost", "1")
    calls = flush.calls
    db.set_meta("after", "1")
    assert flush.calls == calls, "a second fsync of a WAL that lost a page proves nothing"
    main_only = db.db_path.with_name("main-only.db")
    main_only.write_bytes(db.db_path.read_bytes())
    with sqlite3.connect(main_only) as conn:
        assert conn.execute("SELECT value FROM state_meta WHERE key = 'after'").fetchone() == ("1",)


def test_meta_reads_do_not_wait_for_the_writer(db):
    db.set_meta("k", "v")
    got = []
    with db._lock:
        reader = _in_thread(lambda: got.append(db.get_meta("k")))
        reader.join(_WAIT_S)
        assert got == ["v"]


def test_a_configured_level_below_full_is_kept(tmp_path, monkeypatch):
    import hermes_cli.config as config_mod

    monkeypatch.setattr(config_mod, "load_config_readonly", lambda *a, **k: {"database": {"synchronous": "NORMAL"}})
    holder = StoreHolder(tmp_path / "state.db")
    try:
        flush = GatedFlush(monkeypatch)
        holder.set_meta("k", "v")
        assert flush.calls == 0
    finally:
        holder.close()


def _statements(db):
    """Every SQL statement the group flush's checkpoint connection runs."""
    seen = []
    db._group_flush.checkpoint()
    db._group_flush._checkpoint_conn.set_trace_callback(seen.append)
    return seen


def test_the_periodic_checkpoint_is_passive_and_runs_beside_the_writer(db):
    db.set_meta("k", "v")
    seen = _statements(db)
    db._try_wal_checkpoint()
    assert [s for s in seen if "wal_checkpoint" in s] == ["PRAGMA wal_checkpoint(PASSIVE)"]


def test_a_failing_periodic_checkpoint_warns_and_never_raises(db, monkeypatch, caplog):
    def broken():
        raise sqlite3.OperationalError("disk I/O error")

    monkeypatch.setattr(db._group_flush, "checkpoint", broken)
    with caplog.at_level(logging.WARNING, logger="hermes_state"):
        db._try_wal_checkpoint()
    assert any("checkpoint" in r.getMessage() for r in caplog.records)
