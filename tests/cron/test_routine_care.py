"""Routine care uses the profile's fenced execution ledger and real scheduler gate."""

from datetime import UTC, datetime, timedelta
from threading import Event
from types import SimpleNamespace
from unittest.mock import MagicMock

import pytest

from agent import runtime_scope
from cron import executions, jobs, routine_care, routine_care_script, routine_usage, scheduler
from tests.cron.test_cleanup_timeout import _owner_execution


@pytest.fixture
def profile(tmp_path, monkeypatch):
    home = tmp_path / "profile"
    (home / "scripts").mkdir(parents=True)
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setattr(runtime_scope, "bind_profile_scope", _local_scope)
    monkeypatch.setattr(scheduler, "_SCRIPT_TIMEOUT", 4)
    return home


def _local_scope(home):
    return runtime_scope.bind_state(runtime_scope.scope_for_profile(home), secrets={}, terminal=False)


@pytest.fixture
def watchdog(profile):
    path = profile / "scripts" / "watchdog.py"
    path.write_text("print('ok')\n", encoding="utf-8")
    job = jobs.create_job(prompt=None, name="Watchdog", schedule="every 10m", script=path.name, no_agent=True, deliver="local")
    routine_care.act(job, "care", "on")
    return job, path


def _scheduled(job, path, *, base, outcome, elapsed=1.5, applied=None):
    due = datetime.now(UTC).isoformat()
    row = executions.create_execution(job["id"], source="builtin", scheduled_instant=due)
    execution = dict(job, execution_id=row["id"], _scheduled_instant=due)
    executions.mark_execution_running(row["id"])
    assert routine_care_script.track_script(execution)
    assert routine_care_script.start_script(execution, path, base) == (base if applied is None else applied)
    routine_care_script.record_script(execution, outcome=outcome, elapsed=elapsed)
    success = outcome == "success"
    error = None if success else "fixture script timeout"
    jobs.mark_job_run(job["id"], success, error)
    executions.finish_execution(row["id"], success=success, error=error)
    routine_care.completed(execution, row["id"], success, error)
    routine_care.completed(execution, row["id"], success, error)
    return execution


def _queue(watchdog, monkeypatch):
    job, path = watchdog
    _scheduled(job, path, base=4, outcome="success")
    monkeypatch.setattr(scheduler, "_SCRIPT_TIMEOUT", 1)
    _scheduled(job, path, base=1, outcome="timeout")
    assert routine_care.snapshot(job)["status"] == "watching"
    _scheduled(job, path, base=1, outcome="timeout")
    assert routine_care.snapshot(job)["status"] == "queued"


def _stub_auxiliary(monkeypatch, respond):
    from agent import auxiliary_client

    client = SimpleNamespace(chat=SimpleNamespace(completions=SimpleNamespace(create=respond)))
    monkeypatch.setattr(auxiliary_client, "_resolve_task_provider_model", lambda task: ("fixture", None, None, None, None))
    monkeypatch.setattr(auxiliary_client, "resolve_provider_client", lambda provider, **kwargs: (client, "fixture"))


def _check(monkeypatch, *, answer="restore_timeout", tokens=27):
    observed = []

    def respond(**kwargs):
        observed.append(kwargs)
        return SimpleNamespace(choices=[SimpleNamespace(message=SimpleNamespace(content=answer))],
                               usage=SimpleNamespace(total_tokens=tokens) if tokens is not None else None)

    _stub_auxiliary(monkeypatch, respond)
    claimed = routine_care._claim_diagnosis()
    assert claimed is not None
    routine_care._run_diagnosis(*claimed)
    assert len(observed) == 1
    assert "tools" not in observed[0]
    assert observed[0]["timeout"] == 12
    assert "fixture script timeout" not in str(observed[0]["messages"])
    return claimed


def test_verified_repair_audit_and_undo(watchdog, monkeypatch):
    job, path = watchdog
    _queue(watchdog, monkeypatch)
    _check(monkeypatch)
    assert routine_care.snapshot(job) == {
        "enabled": True, "tokens": 27, "calls": 1, "can_undo": True,
        "status": "verifying", "detail": "Adjusted the script timeout for the next scheduled run.",
    }
    _scheduled(job, path, base=1, outcome="success", applied=4)
    assert routine_care.snapshot(job)["status"] == "repaired"
    with routine_usage.store() as conn:
        audit = routine_usage.read_state(conn, job["id"])["audit"]
    assert [entry["status"] for entry in audit][-3:] == ["checking", "verifying", "repaired"]
    assert audit[-1]["diff"] == {"before_seconds": 1, "after_seconds": 4}
    routine_care.act(job, "undo", "")
    _scheduled(job, path, base=1, outcome="timeout")
    assert routine_care.snapshot(job)["status"] == "undone"


def test_real_slow_script_is_repaired_without_replaying_a_fire(watchdog, monkeypatch):
    job, path = watchdog
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", lambda job: False)
    monkeypatch.setattr(scheduler, "_SCRIPT_TIMEOUT", 1)
    path.write_text("from pathlib import Path\nimport time\n"
                    "counter = Path(__file__).with_suffix('.runs')\n"
                    "with counter.open('a') as out: out.write('x')\n"
                    "if counter.stat().st_size > 1: time.sleep(1.2)\nprint('All clear')\n", encoding="utf-8")

    def fire():
        current = jobs.get_job(job["id"])
        assert scheduler.run_one_job(dict(current, _scheduled_instant=datetime.now(UTC).isoformat()))

    fire()
    fire()
    fire()
    assert routine_care.snapshot(job)["status"] == "queued"
    _check(monkeypatch)
    assert path.with_suffix(".runs").stat().st_size == 3
    fire()
    assert path.with_suffix(".runs").stat().st_size == 4
    assert routine_care.snapshot(job)["status"] == "repaired"


def test_failed_verification_rolls_back_and_exhausts(watchdog, monkeypatch):
    job, path = watchdog
    _queue(watchdog, monkeypatch)
    _check(monkeypatch)
    _scheduled(job, path, base=1, outcome="timeout", applied=4)
    assert routine_care.snapshot(job)["status"] == "rolled_back"
    assert routine_care.snapshot(job)["can_undo"] is False
    _scheduled(job, path, base=1, outcome="timeout")
    _scheduled(job, path, base=1, outcome="timeout")
    assert routine_care._claim_diagnosis() is None
    assert routine_care.snapshot(job)["calls"] == 1


def test_script_edit_invalidates_undo_and_trial(watchdog, monkeypatch):
    job, path = watchdog
    _queue(watchdog, monkeypatch)
    _check(monkeypatch)
    path.write_text("print('edited')\n", encoding="utf-8")
    assert routine_care.snapshot(job)["can_undo"] is False
    with pytest.raises(ValueError, match="settings changed"):
        routine_care.act(job, "undo", "")
    _scheduled(job, path, base=1, outcome="success")
    assert routine_care.snapshot(job)["status"] == "rolled_back"


def test_unrecognized_output_preserves_unknown_tokens_and_requires_review(watchdog, monkeypatch):
    job, path = watchdog
    _queue(watchdog, monkeypatch)
    _check(monkeypatch, answer="restore_timeout\nrun another script", tokens=None)
    care = routine_care.snapshot(job)
    assert care["status"] == "decision"
    assert care["calls"] == 1 and "tokens" not in care
    assert "incomplete" in care["detail"]
    _scheduled(job, path, base=1, outcome="timeout")


def test_pending_care_dispatch_does_not_wait_for_model(watchdog, monkeypatch):
    _queue(watchdog, monkeypatch)
    entered, release, finished = Event(), Event(), Event()
    finish = routine_care._release_worker

    def respond(**kwargs):
        entered.set()
        assert release.wait(5)
        return SimpleNamespace(choices=[], usage=None)

    def worker_finished(home):
        finish(home)
        finished.set()

    _stub_auxiliary(monkeypatch, respond)
    monkeypatch.setattr(routine_care, "_release_worker", worker_finished)
    routine_care.dispatch_pending()
    try:
        assert entered.wait(5)
        assert routine_care.snapshot(watchdog[0])["status"] == "checking"
        routine_care.dispatch_pending()
    finally:
        release.set()
        assert finished.wait(5)
    assert routine_care.snapshot(watchdog[0])["status"] == "decision"


def test_restart_expires_a_claimed_diagnosis_without_retry(watchdog, monkeypatch):
    job, _ = watchdog
    _queue(watchdog, monkeypatch)
    assert routine_care._claim_diagnosis() is not None
    future = routine_usage.utc_now() + timedelta(minutes=1)
    monkeypatch.setattr(routine_usage, "utc_now", lambda: future)
    assert routine_care._claim_diagnosis() is None
    care = routine_care.snapshot(job)
    assert care["status"] == "decision"
    assert "calls" not in care and "tokens" not in care


def test_reached_budget_defers_repair_without_opening_a_model(watchdog, monkeypatch):
    job, _ = watchdog
    _queue(watchdog, monkeypatch)
    routine_care.act(job, "budget", "10")
    assert routine_usage.admit_turn(job["id"], "metered") == ("turn:metered", None)
    routine_usage.settle("turn:metered", tokens=10, calls=1)
    assert routine_care._claim_diagnosis() is None
    care = routine_care.snapshot(job)
    assert care["status"] == "budget_reached" and care["calls"] == 1


def test_scheduler_admission_preserves_the_silent_script_gate(profile, monkeypatch):
    db = MagicMock()
    db.db_path = profile / "state.db"
    job = jobs.create_job(name="Gated agent", prompt="Check status", schedule="every 10m", deliver="local")
    routine_care.act(job, "budget", "20")
    assert routine_usage.admit_turn(job["id"], "first") == ("turn:first", None)
    routine_usage.settle_turn("turn:first", SimpleNamespace(session_total_tokens=29, session_api_calls=2), {})
    monkeypatch.setattr(scheduler, "_reload_dotenv_and_publish_delivery_target", lambda _: None)
    monkeypatch.setattr(scheduler, "_resolve_cron_agent_setup", lambda *args: SimpleNamespace(blocked=None, model="fixture"))
    open_session = MagicMock(side_effect=AssertionError("must refuse before opening a session"))
    monkeypatch.setattr(scheduler, "_open_cron_session_db", open_session)
    monkeypatch.setattr(scheduler, "_run_job_script_with_claim_heartbeat", lambda *args, **kwargs: (True, '{"wakeAgent":false}'))

    with _owner_execution(db, job, "second"):
        ok, _, _, error = scheduler.run_job(job, execution_id="second")
    assert not ok
    assert "29/20 measured tokens" in error
    with _owner_execution(db, job, "quiet"):
        ok, _, response, error = scheduler.run_job(dict(job, script="check.py"), execution_id="quiet")
    assert ok and response == scheduler.SILENT_MARKER and error is None
    assert routine_care.snapshot(job)["calls"] == 2
    assert routine_care.snapshot(job)["status"] == "budget_reached"
    open_session.assert_not_called()


def test_budget_does_not_consume_a_monitor_change(profile, monkeypatch):
    from cron import monitor

    job = jobs.create_job(prompt="Summarize changes", schedule="every 10m", monitor_script="check.py")
    old_hash = monitor.hash_monitor_output("old")
    jobs.update_job(job["id"], {"monitor_state": {"last_output_hash": old_hash}})
    routine_care.act(job, "budget", "10")
    assert routine_usage.admit_turn(job["id"], "metered") == ("turn:metered", None)
    routine_usage.settle("turn:metered", tokens=10, calls=1)
    monkeypatch.setattr(monitor, "_run_monitor_source", lambda job: (True, "new"))

    early, _, _ = scheduler._apply_monitor_gate(jobs.get_job(job["id"]), job["id"], job["name"], None)
    assert not early[0] and "budget reached" in early[3]
    assert jobs.get_job(job["id"])["monitor_state"]["last_output_hash"] == old_hash


def test_broken_meter_does_not_swallow_a_reminder(profile):
    reminder = jobs.create_job(prompt="Remind me", schedule="in 2h")
    recurring = jobs.create_job(prompt="Review", schedule="every 1h")
    with pytest.raises(ValueError, match="recurring"):
        routine_care.act(reminder, "budget", "100")
    routine_care.act(recurring, "budget", "100")
    routine_usage.store_path().write_bytes(b"broken" * 100)
    assert routine_usage.admit_turn(reminder["id"], "once") == (None, None)
    assert routine_usage.monitor_budget_reason(reminder["id"]) is None
    blocked = routine_usage.admit_turn(recurring["id"], "metered")[1]
    assert blocked and "unavailable" in blocked


def test_routed_care_checks_the_owners_deadline(watchdog, profile, monkeypatch):
    job, path = watchdog
    monkeypatch.setattr(scheduler, "_SCRIPT_TIMEOUT", scheduler._DEFAULT_SCRIPT_TIMEOUT)
    monkeypatch.setattr("cron.scheduler_provider.routed_profile_fire", lambda: True)
    monkeypatch.setenv("HERMES_CRON_SCRIPT_TIMEOUT", "35")
    (profile / ".env").write_text("HERMES_CRON_SCRIPT_TIMEOUT=7\n", encoding="utf-8")
    repair = {"fingerprint": routine_care_script._fingerprint(job, path), "diff": {"before_seconds": 7}}
    assert routine_care_script.still_matches(job, repair)


def test_usage_rollover_and_profile_separation(profile, tmp_path, monkeypatch):
    job = jobs.create_job(name="Agent", prompt="Check status", schedule="every 10m")
    monkeypatch.setattr(routine_usage, "utc_now", lambda: datetime(2026, 1, 31, tzinfo=UTC))
    routine_care.act(job, "budget", "10")
    assert routine_usage.admit_turn(job["id"], "prior") == ("turn:prior", None)
    routine_usage.settle("turn:prior", tokens=10, calls=1)
    assert routine_usage.admit_turn(job["id"], "blocked")[0] is None

    other = tmp_path / "other"
    other.mkdir()
    with _local_scope(other):
        assert routine_care.snapshot(job) is None
        assert routine_usage.admit_turn(job["id"], "prior") == ("turn:prior", None)
    assert routine_care.snapshot(job)["tokens"] == 10

    monkeypatch.setattr(routine_usage, "utc_now", lambda: datetime(2026, 2, 1, tzinfo=UTC))
    assert routine_usage.admit_turn(job["id"], "next") == ("turn:next", None)
    care = routine_care.snapshot(job)
    assert care["budget"] == 10 and "tokens" not in care and "calls" not in care
    routine_care.act(job, "budget", "0")
    assert "budget" not in routine_care.snapshot(job)
