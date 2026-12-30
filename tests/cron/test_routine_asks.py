"""Scripts say what they need in plain words; the same ask is told once and clears by itself."""

import json

import pytest

from cron import jobs, routine_asks, routine_store, routines, scheduler

PORT_ASK = {"key": "new-port", "subject": "Time for a new qBittorrent port", "body": "Get one from Windscribe.",
            "actions": [{"label": "Open Windscribe", "url": "https://windscribe.com/myaccount"},
                        {"label": "Check again", "run": True}, {"label": "Bad", "url": "javascript:alert(1)"}]}


@pytest.fixture
def home(tmp_path, monkeypatch):
    home = tmp_path / "profile"
    (home / "scripts").mkdir(parents=True)
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", lambda job: False)
    return home


def _guard():
    return jobs.create_job(prompt=None, name="qbittorrent-windscribe-port-guard", schedule="every 60m",
                           script="guard.py", no_agent=True, deliver="local")


def _run(home, job, body):
    (home / "scripts" / "guard.py").write_text(body, encoding="utf-8")
    assert scheduler.run_one_job(jobs.get_job(job["id"]))
    return jobs.get_job(job["id"])


def _open(home, job):
    with routine_store.ledger(home) as conn:
        return {row["key"]: row for row in routine_asks.open_asks(conn, job["id"])}


def _ask_script(ask, code=0):
    return f"import json, sys\nprint('checked')\nprint('PANTHEON_ASK ' + json.dumps({ask!r}))\nsys.exit({code})\n"


def test_the_ask_line_is_parsed_validated_and_kept_plain():
    asks, rest = routine_asks.from_script_output(
        "line one\nPANTHEON_ASK " + json.dumps(PORT_ASK) + "\nPANTHEON_ASK {not json}\nline two")
    ask, = asks
    assert rest == "line one\nline two"
    assert ask["key"] == "new-port" and ask["subject"] == "Time for a new qBittorrent port"
    assert ask["actions"] == [{"label": "Open Windscribe", "url": "https://windscribe.com/myaccount"},
                              {"label": "Check again", "run": True}]
    noisy, _ = routine_asks.from_script_output(
        'PANTHEON_ASK {"subject": "port-guard failed", "body": "Script exited with code 1"}', title="Keep the port open")
    assert noisy[0]["subject"] == "“Keep the port open” needs a hand"


def test_a_script_ask_is_not_a_failure_dedupes_and_clears_when_the_condition_goes_away(home):
    job = _guard()
    for _ in range(3):  # exit 1 with an ask: still a quiet, successful run
        stored = _run(home, job, _ask_script(PORT_ASK, code=1))
        assert stored["last_status"] == "ok" and not stored.get("last_error")
    rows = _open(home, job)
    assert list(rows) == ["new-port"]
    first_opened = rows["new-port"]["opened_at"]
    snapshot = routines.snapshot(home, jobs.list_jobs(True), [])
    need = snapshot["routines"][0]["needs_you"]
    assert need["kind"] == "ask" and need["subject"] == "Time for a new qBittorrent port"
    assert need["body"] == need["reason"] == "Get one from Windscribe." and need["reminder"] == 0
    assert [action["label"] for action in need["actions"]] == ["Open Windscribe", "Check again"]
    # Raised again: same row, same first-told time.
    _run(home, job, _ask_script(PORT_ASK))
    assert _open(home, job)["new-port"]["opened_at"] == first_opened
    # The script runs clean: the ask clears by itself.
    _run(home, job, "print('port is open')\n")
    assert _open(home, job) == {}
    assert routines.snapshot(home, jobs.list_jobs(True), [])["routines"][0]["needs_you"] is None


def test_a_failed_run_without_an_ask_does_not_clear_it(home):
    job = _guard()
    _run(home, job, _ask_script(PORT_ASK))
    _run(home, job, "import sys\nsys.exit(2)\n")
    assert list(_open(home, job)) == ["new-port"]


def test_reminders_count_whole_periods():
    assert routine_asks.reminder("2026-12-20T08:00:00+00:00", "2026-12-21T07:59:00+00:00", 24) == 0
    assert routine_asks.reminder("2026-12-20T08:00:00+00:00", "2026-12-21T08:00:00+00:00", 24) == 1
    assert routine_asks.reminder("2026-12-20T08:00:00+00:00", "2026-12-25T08:00:00+00:00", 0) == 0
