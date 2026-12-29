"""The kanban-video-orchestrator monitor must alert on what the real ``hermes kanban --json`` prints."""
import importlib.util
import shlex
import time
from pathlib import Path
from types import SimpleNamespace

import pytest

from hermes_cli import kanban, kanban_db as kb, kanban_db_connect as kbc

SCRIPT = (Path(__file__).resolve().parents[2] / "optional-skills" / "creative"
          / "kanban-video-orchestrator" / "scripts" / "monitor.py")


@pytest.fixture(params=[("pantheon", "hermes"), ("hermes",)], ids=["current", "alias-only"])
def monitor(tmp_path, monkeypatch, request):
    installed = request.param
    home = tmp_path / ".hermes"
    home.mkdir()
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    kb.init_db()
    spec = importlib.util.spec_from_file_location("kanban_video_monitor", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)

    monkeypatch.setattr(module, "shutil", SimpleNamespace(which=lambda name: name if name in installed else None))

    def run_cli(argv, **_kwargs):
        assert argv[:2] == [installed[0], "kanban"]
        return SimpleNamespace(returncode=0, stdout=kanban.run_slash(shlex.join(argv[2:])))

    monkeypatch.setattr(module.subprocess, "run", run_cli)
    return module


def _claimed(conn, title, *, run_age, first_start_age=None, heartbeat_age=None, max_runtime=None, failed_runs=0):
    """A running task whose current run began ``run_age`` seconds ago."""
    now = int(time.time())
    tid = kb.create_task(conn, title=title, assignee="renderer", tenant="film", max_runtime_seconds=max_runtime)
    assert kb.claim_task(conn, tid)
    with kb.write_txn(conn):
        conn.execute("UPDATE tasks SET started_at = ? WHERE id = ?", (now - (first_start_age or run_age), tid))
        conn.execute("UPDATE task_runs SET started_at = ? WHERE task_id = ?", (now - run_age, tid))
        run_id = conn.execute("SELECT current_run_id FROM tasks WHERE id = ?", (tid,)).fetchone()[0]
        for _ in range(failed_runs):
            conn.execute("INSERT INTO task_runs (task_id, profile, status, outcome, started_at, ended_at) "
                         "VALUES (?, 'renderer', 'crashed', 'crashed', ?, ?)", (tid, now - 9000, now - 8000))
        if heartbeat_age is not None:
            conn.execute("INSERT INTO task_events (task_id, run_id, kind, created_at) VALUES (?, ?, 'heartbeat', ?)",
                         (tid, run_id, now - heartbeat_age))
    return tid


@pytest.mark.parametrize("alert, state", [
    ("STUCK", {"run_age": 900, "heartbeat_age": 600}),
    ("STUCK", {"run_age": 900}),  # never sent a heartbeat at all
    ("OVERTIME", {"run_age": 900, "heartbeat_age": 5, "max_runtime": 600}),
    ("FLAPPING", {"run_age": 30, "heartbeat_age": 5, "failed_runs": 2}),
])
def test_alert_fires_from_cli_json(monitor, alert, state):
    with kbc.connect_closing() as conn:
        tid = _claimed(conn, "render", **state)
    _tasks, issues = monitor.snapshot("film")
    assert [issue.split(" (")[0] for issue in issues] == [f"{alert}: {tid}"]


def test_healthy_retry_is_quiet(monitor):
    """The runtime cap is per run, so time spent in an earlier attempt does not count."""
    with kbc.connect_closing() as conn:
        _claimed(conn, "render", run_age=60, first_start_age=9000, heartbeat_age=5, max_runtime=600, failed_runs=1)
        kb.create_task(conn, title="not started", assignee="renderer", tenant="film")
    tasks, issues = monitor.snapshot("film")
    assert len(tasks) == 2
    assert issues == []
