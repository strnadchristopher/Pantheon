"""Backend update jobs: live workers are proven by an OS lock, never by a recorded pid alone."""
import os
import subprocess
import sys
import textwrap
import time

import pytest

from hermes_cli import fork_runtime_release as fork
from hermes_cli import fork_runtime_update as update

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="POSIX worker fixtures")

BETA = fork.Release.beta("b" * 40)


def _job(root, **fields):
    job = {"action": "stage", "channel": "beta", "build": BETA.build, "commit": BETA.commit,
           "run_id": "run", "run_lock": True, "state": "running", "pid": None,
           "started_at": time.time(), "error": None, **fields}
    root.mkdir(parents=True, exist_ok=True)
    fork._atomic_json(root / update.JOB, job)
    return job


def _holder(root):
    """A separate process holding the run lock (flock, like a live worker) until stdin closes."""
    path = root / "job" / update.RUN_LOCK
    path.parent.mkdir(parents=True, exist_ok=True)
    script = textwrap.dedent(f"""
        import fcntl, sys
        stream = open({str(path)!r}, "a+b")
        fcntl.flock(stream, fcntl.LOCK_EX)
        print("held", flush=True)
        sys.stdin.read()
    """)
    proc = subprocess.Popen([sys.executable, "-c", script], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, cwd=os.getcwd())
    assert proc.stdout is not None and proc.stdout.readline().strip() == "held"
    return proc


def test_job_whose_worker_died_is_failed_even_when_its_pid_was_reused(tmp_path, monkeypatch):
    root = tmp_path / "runtime"
    # The pid now belongs to an unrelated live process (this one); nobody holds the run lock.
    _job(root, pid=os.getpid())
    monkeypatch.setattr(update, "_pid_exists", lambda pid: True)
    job = update.read_job(root)
    assert job["state"] == "failed"
    assert "stopped" in job["error"]
    # A leftover lock file from a crashed worker is not ownership either.
    (root / "job").mkdir(exist_ok=True)
    (root / "job" / update.RUN_LOCK).touch()
    _job(root, pid=os.getpid())
    assert update.read_job(root)["state"] == "failed"


def test_live_worker_is_never_broken_or_duplicated(tmp_path, monkeypatch):
    root = tmp_path / "runtime"
    holder = _holder(root)
    try:
        _job(root, pid=holder.pid)
        # Even if the pid check were wrong, the held lock keeps the job running.
        monkeypatch.setattr(update, "_pid_exists", lambda pid: False)
        for _ in range(3):
            assert update.read_job(root)["state"] == "running"
        # A second worker for a fresh claim refuses to run beside the live one.
        _job(root, run_id="second", pid=None)
        ran = []
        monkeypatch.setattr(fork, "stage", lambda *args, **_: ran.append(args))
        assert update.run_job(root, "stage", "beta", BETA.build, "second") == 1
        assert ran == []
        assert update.read_job(root)["pid"] is None
    finally:
        assert holder.stdin is not None
        holder.stdin.close()
        holder.wait(timeout=10)
    # The holder exited without cleanup; the OS released the lock with it.
    assert not update._run_lock_held(root)


def test_failed_worker_releases_the_lock_and_records_the_failure(tmp_path, monkeypatch):
    root = tmp_path / "runtime"
    _job(root)

    def fail(*args, **_):
        assert update._run_lock_held(root)
        raise ValueError("Build failed")

    monkeypatch.setattr(fork, "latest", lambda _: BETA)
    monkeypatch.setattr(fork, "stage", fail)
    assert update.run_job(root, "stage", "beta", BETA.build, "run") == 1
    job = update.read_job(root)
    assert (job["state"], job["error"]) == ("failed", "Build failed")
    assert not update._run_lock_held(root)


def test_legacy_job_without_run_lock_still_trusts_its_pid(tmp_path, monkeypatch):
    root = tmp_path / "runtime"
    _job(root, pid=12345, run_lock=False)
    monkeypatch.setattr(update, "_pid_exists", lambda pid: True)
    assert update.read_job(root)["state"] == "running"
    monkeypatch.setattr(update, "_pid_exists", lambda pid: False)
    assert update.read_job(root)["state"] == "failed"


def test_concurrent_claims_start_one_worker(tmp_path, monkeypatch):
    root = tmp_path / "runtime"
    monkeypatch.setattr(update, "_spawn", lambda *args: None)
    first = update._start(root, "stage", "beta", BETA)
    second = update._start(root, "stage", "beta", BETA)
    assert first["run_id"] == second["run_id"]
    assert first["run_lock"] is True


@pytest.mark.parametrize("selected, newest, moved", [
    (BETA, BETA, False),
    (BETA, fork.Release.beta("c" * 40), True),
    (fork.Release.parse("20261211.0715-" + "b" * 12, "b" * 40),
     fork.Release.parse("20261212.0715-" + "c" * 12, "c" * 40), True),
    # A newer explicitly selected stable build is kept; an older manifest is not a change.
    (fork.Release.parse("20261212.0715-" + "c" * 12, "c" * 40),
     fork.Release.parse("20261211.0715-" + "b" * 12, "b" * 40), False),
])
def test_update_click_re_resolves_the_channel(tmp_path, monkeypatch, selected, newest, moved):
    from hermes_cli import version_info

    root = tmp_path / "runtime"
    monkeypatch.setattr(fork, "release_root", lambda: root)
    monkeypatch.setattr(fork, "_selected_release", lambda _: selected)
    monkeypatch.setattr(fork, "latest", lambda _: newest)
    monkeypatch.setattr(version_info, "get_code_identity", lambda: {"sha": "a" * 40})
    monkeypatch.setattr(update, "_active_work", list)
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    spawned = []
    monkeypatch.setattr(update, "_spawn", lambda *args: spawned.append(args))
    name = "beta" if selected.is_beta else "stable"
    result = update.start_update(name, selected.build)
    assert result.get("moved", False) is moved
    assert result["ok"] is (not moved)
    assert len(spawned) == (0 if moved else 1)


def test_update_click_with_unreadable_feed_does_not_cut_over(tmp_path, monkeypatch):
    from hermes_cli import version_info

    monkeypatch.setattr(fork, "release_root", lambda: tmp_path)
    monkeypatch.setattr(fork, "_selected_release", lambda _: BETA)
    monkeypatch.setattr(version_info, "get_code_identity", lambda: {"sha": "a" * 40})

    def offline(_):
        raise ValueError("Invalid Pantheon beta branch ref")

    monkeypatch.setattr(fork, "latest", offline)
    spawned = []
    monkeypatch.setattr(update, "_spawn", lambda *args: spawned.append(args))
    result = update.start_update("beta", BETA.build)
    assert result["ok"] is False and "Invalid" in result["message"]
    assert spawned == []
