"""A failed routine run starts one repair at once; repairs back off, fix quietly or ask plainly."""

import json

import pytest

from cron import jobs, plain_notice, routine_asks, routine_repair, routine_store, routines, scheduler

BOOKMARKS_FAILS = "echo 'bookmark-pipeline: source_incomplete' >&2\nexit 1\n"


@pytest.fixture
def home(tmp_path, monkeypatch):
    home = tmp_path / "profile"
    (home / "scripts").mkdir(parents=True)
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", lambda job: False)
    return home


def _config(home, **repair):
    (home / "config.yaml").write_text("cron:\n  routine_repair: " + json.dumps(repair) + "\n", encoding="utf-8")


def _routine(home, body="echo ok\n", **extra):
    (home / "scripts" / "bookmarks.sh").write_text(body, encoding="utf-8")
    return jobs.create_job(prompt=None, name="x-bookmarks-collector", schedule="every 15m", script="bookmarks.sh",
                           no_agent=True, deliver="local", **extra)


def _run(home, job, body=None):
    if body is not None:
        (home / "scripts" / "bookmarks.sh").write_text(body, encoding="utf-8")
    assert scheduler.run_one_job(jobs.get_job(job["id"]))


def _repairs():
    return [job for job in jobs.list_jobs(True) if job.get("repair_of")]


def _state(home, job):
    with routine_store.ledger(home) as conn:
        return routine_repair._read(conn, job["id"])


def _row(home, job):
    data = routines.snapshot(home, jobs.list_jobs(True), [])
    return next(row for row in data["routines"] if row["id"] == job["id"]), data


def _verdict(**fields):
    return "I looked into it.\n```json\n" + json.dumps(fields) + "\n```"


def test_a_failing_script_starts_exactly_one_repair_with_everything_it_needs(home):
    job = _routine(home)
    _run(home, job)  # a good run, for comparison
    _run(home, job, BOOKMARKS_FAILS)
    repair, = _repairs()
    assert repair["repair_of"] == job["id"] and repair["max_turns"] == 40
    assert repair["deliver"] == "local" and repair["routine_notify"] == "off" and not repair.get("no_agent")
    assert repair["next_run_at"] and repair["repeat"]["times"] == 1
    assert _state(home, job)["status"] == "investigating"
    dossier = next((home / "cron" / "repairs" / job["id"]).glob("*.md")).read_text()
    assert str(home / "cron" / "repairs" / job["id"]) in repair["prompt"]
    assert "bookmark-pipeline: source_incomplete" in dossier            # the failing run's stderr
    assert "Script exited with code 1" in dossier
    assert "## Last good run" in dossier and "ok" in dossier            # what it looked like when it worked
    assert BOOKMARKS_FAILS.strip().splitlines()[0] in dossier            # the script source
    assert "## Recent history" in dossier
    # Raw output never enters the prompt itself.
    assert "source_incomplete" not in repair["prompt"]
    # The repair run is part of the routine, not a routine of its own.
    row, data = _row(home, job)
    assert [r["id"] for r in data["routines"]] == [job["id"]]
    assert row["repair"]["status"] == "investigating" and row["repair"]["headline"] == "Pantheon is looking into it"
    assert row["needs_you"] is None  # Pantheon is on it; nobody is told yet


def test_the_failure_ping_is_withheld_while_repair_owns_the_routine(home):
    job = _routine(home)
    content, *_rest = scheduler._compose_run_delivery(
        jobs.get_job(job["id"]), success=False, error="Script exited with code 1", final_response="", output_file=None)
    assert content == ""
    _config(home, enabled=False)
    content, *_rest = scheduler._compose_run_delivery(
        jobs.get_job(job["id"]), success=False, error="Script exited with code 1", final_response="", output_file=None)
    assert content


def test_the_storm_twenty_identical_failures_make_one_repair_and_one_ask(home):
    job = _routine(home, BOOKMARKS_FAILS)
    for _ in range(10):
        _run(home, job)
    repair, = _repairs()
    routine_repair.finish(repair, success=True, session_id="repair-session", error=None, response=_verdict(
        outcome="needs_you", cause="X stopped letting the collector export bookmarks.", changed="",
        subject="Log in to X again", body="The bookmarks export is empty. Check that X still lets you export.",
        actions=[{"label": "Open X", "url": "https://x.com/i/bookmarks"}]))
    for _ in range(10):
        _run(home, job)
    assert len(_repairs()) == 1
    with routine_store.ledger(home) as conn:
        asks = routine_asks.open_asks(conn, job["id"])
    ask, = asks
    assert ask["subject"] == "Log in to X again" and ask["source"] == "repair"
    assert ask["note"] == "It keeps checking quietly and clears this when it works again."
    row, _ = _row(home, job)
    assert row["needs_you"]["kind"] == "ask" and row["needs_you"]["actions"][0]["label"] == "Open X"
    assert row["repair"]["status"] == "needs_you" and row["repair"]["session_id"] == "repair-session"
    assert jobs.get_job(job["id"])["state"] != "paused"  # a script keeps checking, quietly
    # It works again: the ask clears by itself.
    _run(home, job, "echo ok\n")
    with routine_store.ledger(home) as conn:
        assert routine_asks.open_asks(conn, job["id"]) == []
    assert _row(home, job)[0]["needs_you"] is None


def test_a_fixed_repair_is_verified_by_a_green_run_and_tells_nobody(home):
    job = _routine(home, BOOKMARKS_FAILS)
    _run(home, job)
    repair, = _repairs()
    routine_repair.finish(repair, success=True, session_id="s", error=None, response=_verdict(
        outcome="fixed", cause="The export folder moved.", changed="Pointed the script at the new folder.",
        verified=True))
    assert _state(home, job)["status"] == "verifying"
    assert jobs.get_job(job["id"])["manual_run_at"]  # run again at once to prove it
    _run(home, job, "echo 'All clear.'\n")
    state = _state(home, job)
    assert state["status"] == "fixed"
    row, data = _row(home, job)
    assert row["needs_you"] is None and data["items"] == []
    assert any(entry["status"] == "repair_fixed" and "export folder moved" in entry["summary"]
               for entry in row["history"])
    with routine_store.ledger(home) as conn:
        assert routine_asks.open_asks(conn, job["id"]) == []


def test_a_fix_that_does_not_hold_asks_once_instead_of_repairing_again(home):
    job = _routine(home, BOOKMARKS_FAILS)
    _run(home, job)
    repair, = _repairs()
    routine_repair.finish(repair, success=True, session_id="s", error=None, response=_verdict(
        outcome="fixed", cause="Stale lock.", changed="Removed the lock.", verified=True))
    for _ in range(3):
        _run(home, job)
    assert len(_repairs()) == 1
    need = _row(home, job)[0]["needs_you"]
    assert need["kind"] == "ask" and plain_notice.is_plain(need["subject"], need["body"])
    assert "didn't hold" in need["body"]


def test_not_a_failure_marks_the_exit_code_so_it_stops_counting(home):
    job = _routine(home, "echo 'nothing new'\nexit 1\n")
    _run(home, job)
    repair, = _repairs()
    routine_repair.finish(repair, success=True, session_id="s", error=None, response=_verdict(
        outcome="not_failure", cause="The script exits 1 when there is nothing new.", quiet_exit_codes=[1]))
    assert jobs.get_job(job["id"])["quiet_exit_codes"] == [1]
    _run(home, job)
    stored = jobs.get_job(job["id"])
    assert stored["last_status"] == "ok"
    row, _ = _row(home, job)
    assert row["state"] != "error" and row["needs_you"] is None and row["repair"]["status"] == "not_failure"


def test_an_unusable_verdict_becomes_a_plain_ask_and_an_agent_routine_is_paused(home):
    job = jobs.create_job(prompt="Summarize the news", name="news-digest", schedule="every 1h", deliver="local")
    routine_repair.observe(job, success=False, error="RuntimeError: boom", delivery_error=None, execution_id="e1")
    repair, = _repairs()
    routine_repair.finish(repair, success=True, session_id="s", error=None,
                          response=_verdict(outcome="needs_you", subject="news-digest failed", body="exit code 1"))
    need = _row(home, job)[0]["needs_you"]
    assert need["subject"] == "“Send the news digest” needs a hand"
    assert plain_notice.is_plain(need["subject"], need["body"])
    assert jobs.get_job(job["id"])["state"] == "paused"
    assert "Paused until this is sorted" in need["note"]


def _never_starts(job):
    raise RuntimeError("cron external worker exited before ownership acknowledgement (exit -15)")


def test_a_run_that_never_started_is_quiet_until_it_happens_again(home, monkeypatch):
    job = _routine(home)
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", _never_starts)
    _run(home, job)
    assert _row(home, job)[0]["state"] == "error" and _row(home, job)[0]["needs_you"] is None
    assert _repairs() == []
    _run(home, job)
    assert len(_repairs()) == 1 and _state(home, job)["status"] == "investigating"
    assert _row(home, job)[0]["needs_you"] is None


def test_a_missed_start_is_repaired_at_once_when_the_next_run_is_far_off(home, monkeypatch):
    job = _routine(home)
    jobs.update_job(job["id"], {"schedule": "every 24h"})
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", _never_starts)
    _run(home, job)
    assert len(_repairs()) == 1


def test_a_run_that_keeps_not_starting_is_told_when_self_repair_is_off(home, monkeypatch):
    _config(home, enabled=False)
    job = _routine(home)
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", _never_starts)
    _run(home, job)
    assert _row(home, job)[0]["needs_you"] is None
    _run(home, job)
    assert _row(home, job)[0]["needs_you"]["kind"] == "failed"


def test_self_repair_turns_off_per_routine_and_globally(home):
    job = _routine(home, BOOKMARKS_FAILS, )
    jobs.update_job(job["id"], {"routine_repair": False})
    _run(home, job)
    assert _repairs() == []
    jobs.update_job(job["id"], {"routine_repair": True})
    _config(home, enabled=False)
    _run(home, job)
    assert _repairs() == []
    row, _ = _row(home, job)
    assert row["needs_you"]["kind"] == "failed" and plain_notice.is_plain(row["needs_you"]["subject"],
                                                                          row["needs_you"]["body"])


def test_daily_caps_wait_instead_of_repairing(home):
    _config(home, per_routine_per_day=1)
    job = _routine(home, BOOKMARKS_FAILS)
    _run(home, job)
    repair, = _repairs()
    routine_repair.finish(repair, success=True, session_id="s", error=None,
                          response=_verdict(outcome="needs_you", subject="Log in to X again", body="Then run it."))
    _run(home, job, "echo 'a different problem' >&2\nexit 2\n")  # new failure, but the cap is used
    assert len(_repairs()) == 1 and _state(home, job)["status"] == "waiting"


def test_verdicts_are_read_from_the_last_json_block():
    text = "```json\n{\"outcome\": \"fixed\"}\n```\nthen\n```json\n{\"outcome\": \"needs_you\"}\n```"
    assert routine_repair.parse_verdict(text) == {"outcome": "needs_you"}
    assert routine_repair.parse_verdict("no verdict") == {}
    assert routine_repair.parse_verdict("```json\n{\"outcome\": \"maybe\"}\n```") == {}
