"""Reserving a build machine: scripts/host-reserve writes it, scripts/host-open refuses by it."""
from datetime import datetime
from importlib import import_module
from pathlib import Path
import subprocess
import sys
import time
from zoneinfo import ZoneInfo

import pytest

SCRIPTS = Path(__file__).resolve().parents[2] / "apps" / "desktop-gpui" / "scripts"


@pytest.fixture
def queue(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "hermes"))
    monkeypatch.delenv("COMPUTE_JOB", raising=False)
    store = import_module("plugins.compute-scheduler.store")
    with store.opened() as db:
        db.execute("UPDATE hosts SET hours='always'")
        db.commit()
        yield store, db


def _run(script, *args):
    run = subprocess.run([sys.executable, str(SCRIPTS / script), *args], capture_output=True, text=True, timeout=30, check=False)
    return run.returncode, run.stdout + run.stderr


def _in(seconds):
    return datetime.fromtimestamp(time.time() + seconds, ZoneInfo("America/Chicago")).strftime("%Y-%m-%dT%H:%M:%S")


def _reserve(until=3600, *more):
    return _run("host-reserve", "add", "archie", "--until", _in(until), "--by", "Gwen", "--why", "a benchmark", *more)


def _say(queue, available, until=None):
    store, db = queue
    store.set_override(db, "archie", time.time(), available=available, until=until, who="Noah", words="his words")
    db.commit()


def test_a_reserved_machine_is_refused_with_who_and_why_until_it_is_ended(queue):
    code, said = _reserve()
    assert code == 0, said
    code, why = _run("host-open", "archie")
    assert code == 1 and "reserved by Gwen" in why and "a benchmark" in why
    assert _run("host-open", "haiku") == (0, "")
    assert _run("host-reserve", "end", said.split()[0]) == (0, "")
    assert _run("host-open", "archie") == (0, "")
    assert _run("host-reserve", "end", said.split()[0])[0] == 1


def test_a_reservation_that_began_inside_the_weekly_hours_closes_them(queue):
    _, db = queue
    db.execute("UPDATE hosts SET hours='Mon-Sun 00:00-24:00'")
    db.commit()
    _reserve()
    db.execute("UPDATE reservations SET start=start-60")
    db.commit()
    assert "reserved by Gwen" in _run("host-open", "archie")[1]


def test_it_begins_and_expires_by_itself(queue):
    _, db = queue
    assert _reserve(7200, "--from", _in(3600))[0] == 0
    assert _run("host-open", "archie") == (0, "")
    db.execute("UPDATE reservations SET start=start-3700")
    db.commit()
    assert _run("host-open", "archie")[0] == 1
    db.execute("UPDATE reservations SET until=?", (time.time() - 1,))
    db.commit()
    assert _run("host-open", "archie") == (0, "")


@pytest.mark.parametrize("args", [("--until", _in(13 * 3600)), ("--until", _in(-60)), ()])
def test_an_end_within_twelve_hours_is_required(queue, args):
    assert _run("host-reserve", "add", "archie", *args, "--by", "Gwen", "--why", "x")[0] != 0
    assert _run("host-open", "archie") == (0, "")


def test_his_later_word_wins_and_his_earlier_one_does_not(queue):
    _say(queue, available=True)
    _reserve()
    assert _run("host-open", "archie")[0] == 1
    _say(queue, available=True)
    assert _run("host-open", "archie") == (0, "")


def test_a_reservation_holds_again_where_his_word_ends(queue):
    store, db = queue
    _reserve(7200)
    now = time.time()
    _say(queue, available=True, until=now + 3600)
    host = store.host(db, "archie")
    assert store.free(db, host, now)[0].end == now + 3600
    assert store.reservation(db, "archie", now + 3700)["who"] == "Gwen"


def test_his_own_closure_and_pause_stay_when_a_reservation_ends(queue):
    _, db = queue
    _say(queue, available=False)
    number = _reserve()[1].split()[0]
    assert "until further notice" in _run("host-open", "archie")[1]
    _run("host-reserve", "end", number)
    assert _run("host-open", "archie")[0] == 1
    db.execute("DELETE FROM overrides")
    db.execute("INSERT INTO pauses VALUES ('archie', 'him', 0)")
    db.commit()
    _reserve()
    assert "paused" in _run("host-open", "archie")[1]


def test_a_queue_job_gets_past_only_when_he_asked_for_it(queue, monkeypatch):
    store, db = queue
    _reserve()
    job = store.add(db, title="t", host="archie", command="true", resources="[]", seconds=60, fallback="wait", state="running")
    db.commit()
    monkeypatch.setenv("COMPUTE_JOB", job)
    assert "reserved by Gwen" in _run("host-open", "archie")[1]
    store.change(db, job, asked="run it now please")
    db.commit()
    assert _run("host-open", "archie") == (0, "")


def test_an_older_gateways_queue_file_gains_only_the_reservations(queue):
    _, db = queue
    for table in ("reservations", "overrides", "pauses", "placements", "limits", "reports"):
        db.execute(f"DROP TABLE {table}")
    db.execute("DELETE FROM hosts WHERE name='noah'")
    db.execute("PRAGMA user_version=0")
    db.commit()

    def shape():
        return {row["name"] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}

    before = shape()
    assert _run("host-open", "archie") == (0, "")
    code, said = _reserve()
    assert code == 0 and "scheduler ignores reservations" in said
    assert _run("host-open", "archie")[0] == 1
    assert shape() == before | {"reservations"}
    assert db.execute("PRAGMA user_version").fetchone()[0] == 0
    assert not db.execute("SELECT 1 FROM hosts WHERE name='noah'").fetchone()


def test_the_script_knows_the_schedulers_version(queue):
    assert "scheduler ignores" not in _reserve()[1]
