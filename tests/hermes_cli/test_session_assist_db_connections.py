"""session_assist.db keeps its connections open, reads beside a writer, and follows a replaced file."""
import threading

import pytest

from hermes_cli import session_assist_db as assist

pytestmark = pytest.mark.platforms("linux", "macos")


def test_calls_reuse_the_open_connections(tmp_path, monkeypatch):
    opened, real = [], assist.open_db

    def counted(*args, **kwargs):
        opened.append(1)
        return real(*args, **kwargs)

    monkeypatch.setattr(assist, "open_db", counted)
    for i in range(10):
        assist.bump_project_checks(tmp_path, "s")
        assert assist.get(tmp_path, "s")["project_checks"] == i + 1
    assert len(opened) <= 2


def test_a_read_does_not_wait_for_a_writer(tmp_path):
    assist.bump_project_checks(tmp_path, "s")
    got = []
    with assist.connect(tmp_path, write=True) as conn:
        conn.execute("BEGIN IMMEDIATE")
        reader = threading.Thread(target=lambda: got.append(assist.get(tmp_path, "s")["project_checks"]), daemon=True)
        reader.start()
        reader.join(10)
        conn.execute("ROLLBACK")
    assert got == [1]


def test_a_removed_file_is_created_again(tmp_path):
    assist.bump_project_checks(tmp_path, "s")
    path = assist.db_path(tmp_path)
    for file in path.parent.glob(path.name + "*"):
        file.unlink()
    assert assist.bump_project_checks(tmp_path, "s") == 1
