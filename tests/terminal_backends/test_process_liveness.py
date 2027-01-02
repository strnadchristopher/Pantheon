"""Exercise the real process heartbeat with a frozen local job."""

import os
import signal
import sys
import time
from queue import Empty

import pytest

from agent.activity_ledger import ActivityLedger, project_activity
from agent.completion_notices.rendering import format_process_notification
from terminal_backends.process_registry import ProcessRegistry
from terminal_backends.process_registry_activity import session_process_activity


def _events_until(registry, kind, timeout=10):
    deadline = time.monotonic() + timeout
    while deadline > time.monotonic():
        try:
            event = registry.completion_queue.get(timeout=max(0, deadline - time.monotonic()))
        except Empty:
            break
        if event.get("type") == kind:
            return event
    pytest.fail(f"No {kind} process notification before timeout")


@pytest.mark.skipif(sys.platform != "linux", reason="requires SIGSTOP and Linux CPU counters")
def test_frozen_subprocess_stalls_and_wakes_only_its_owner(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    (tmp_path / "config.yaml").write_text("agent: {turn_liveness: {process_stall_s: 0.2}}\n", encoding="utf-8")
    monkeypatch.setattr("terminal_backends.process_registry.HEARTBEAT_TICK_SECONDS", 0.05)
    registry = ProcessRegistry()
    session = registry.spawn_local("printf 'started\n'; kill -STOP $$; exec sleep 30",
                                   cwd=str(tmp_path), session_key="test-session")
    session.notify_on_complete = True
    try:
        notice = _events_until(registry, "process_stalled")
        assert notice["session_id"] == session.id
        assert notice["session_key"] == "test-session"
        assert "Inspect, kill, or restart" in format_process_notification(notice)
        evidence, waiting = session_process_activity(registry, ("test-session",))
        assert not waiting
        projected = project_activity(ActivityLedger("test-session").recent(), processes=evidence)
        assert projected["state"] == "stalled"
        assert projected["background"][0]["last_output_at"] >= session.started_at
        assert projected["background"][0]["cpu_seconds_delta"] == 0
        assert registry.poll(session.id)["stalled"] is True
        assert session_process_activity(registry, ("another-session",)) == ([], ())
    finally:
        if session.process and session.process.poll() is None:
            session.process.send_signal(signal.SIGCONT)
        registry.kill_process(session.id)


@pytest.mark.skipif(sys.platform != "linux", reason="requires /proc/<pid>/wchan")
def test_job_waiting_on_a_timer_is_not_stalled(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    (tmp_path / "config.yaml").write_text("agent: {turn_liveness: {process_stall_s: 0.2}}\n", encoding="utf-8")
    monkeypatch.setattr("terminal_backends.process_registry.HEARTBEAT_TICK_SECONDS", 0.05)
    registry = ProcessRegistry()
    session = registry.spawn_local("sleep 30; echo done", cwd=str(tmp_path), session_key="test-session")
    session.notify_on_complete = True
    try:
        deadline = time.monotonic() + 1.5  # several stall windows
        while time.monotonic() < deadline:
            time.sleep(0.05)  # health: allow HX013 -- the job must sit idle for real time
            assert registry.poll(session.id).get("stalled") is not True
        _, waiting = session_process_activity(registry, ("test-session",))
        assert waiting == (session.id,)
    finally:
        registry.kill_process(session.id)


@pytest.mark.skipif(sys.platform != "linux", reason="requires Linux read_chars/write_chars counters")
def test_quiet_job_moving_bytes_is_not_stalled_until_the_bytes_stop(tmp_path, monkeypatch):
    """``ssh host 'job > log'`` waiting on remote work: no local CPU, no output, no disk writes, only
    bytes on its socket. A FIFO reader is the same shape. It stays live while bytes flow and stalls
    once they stop. ``dd`` rather than ``cat``: newer coreutils ``cat`` splices to /dev/null, which
    moves bytes without the read()/write() that ``ssh`` does and the counters see."""
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    (tmp_path / "config.yaml").write_text("agent: {turn_liveness: {process_stall_s: 0.4}}\n", encoding="utf-8")
    monkeypatch.setattr("terminal_backends.process_registry.HEARTBEAT_TICK_SECONDS", 0.05)
    fifo = tmp_path / "wire"
    os.mkfifo(fifo)
    registry = ProcessRegistry()
    session = registry.spawn_local(f"exec dd if='{fifo}' of=/dev/null bs=1 status=none", cwd=str(tmp_path), session_key="test-session")
    session.notify_on_complete = True
    wire = os.open(fifo, os.O_WRONLY)  # blocks until cat has the read end, so the job is up
    try:
        deadline = time.monotonic() + 1.6  # four stall windows of keepalive-only traffic
        while time.monotonic() < deadline:
            os.write(wire, b"k")
            time.sleep(0.05)  # health: allow HX013 -- paces the keepalive trickle, which is the behaviour under test
            assert registry.poll(session.id).get("stalled") is not True
        evidence, waiting = session_process_activity(registry, ("test-session",))
        assert waiting == (session.id,)
        assert project_activity([], processes=evidence, waiting=waiting)["state"] == "waiting_on_background"

        notice = _events_until(registry, "process_stalled")  # the wire goes silent: a hung job
        assert notice["session_id"] == session.id
        evidence, waiting = session_process_activity(registry, ("test-session",))
        assert not waiting
        assert project_activity([], processes=evidence)["state"] == "stalled"
    finally:
        os.close(wire)
        registry.kill_process(session.id)


@pytest.mark.skipif(sys.platform == "win32", reason="requires a POSIX shell")
def test_process_handoff_moves_activity_to_its_new_owner(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    registry = ProcessRegistry()
    session = registry.spawn_local("exec sleep 30", cwd=str(tmp_path),
                                   task_id="child-task", session_key="child-session")
    session.notify_on_complete = True
    try:
        assert registry.transfer_ownership(session.id, from_owner="child-task", to_owner="parent-task",
                                           to_task_id="parent-task", to_session_key="parent-session")
        assert session_process_activity(registry, ("child-session",)) == ([], ())
        _, waiting = session_process_activity(registry, ("parent-session",))
        assert waiting == (session.id,)
        assert ActivityLedger("parent-session").recent()[-1].ref == session.id
    finally:
        registry.kill_process(session.id)
