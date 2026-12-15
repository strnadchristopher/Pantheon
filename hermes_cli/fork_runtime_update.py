"""The desktop's one-button backend update.

A release the check detects is staged and selected in the background (what ``fork-runtime
apply`` does). The Update backend button then runs a one-shot cutover of the two Linux user
services: stop them, point both at the selected release, start them, verify the running
build and roll back when it does not verify. The cutover runs in a transient systemd
unit, so stopping the gateway and dashboard leaves the restart worker running.
"""
from __future__ import annotations

import contextlib
import json
import os
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

import httpx

from gateway.status import _pid_exists
from hermes_cli import fork_runtime_release as release
from hermes_cli._subprocess_compat import popen_detached, reap_in_background
from hermes_platform.resolver import locate_command

JOB = "update-job.json"
LOG = "update-job.log"
WAITING = "Waiting for active work to finish"
# A job that has not recorded its own pid yet is still starting.
START_GRACE = 30
VERIFY_TIMEOUT = 120
IDLE_TIMEOUT = 120
STAGE_RETRY_DELAY = 60
_FAILURES = (OSError, ValueError, KeyError, TypeError, httpx.HTTPError, subprocess.SubprocessError)
# The transient unit starts from the user manager's environment, not this process's.
_ENVIRONMENT = ("PATH", "HOME", "LANG", "LC_ALL", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "SSL_CERT_FILE", "SSL_CERT_DIR",
                "HERMES_FORK_CHANNEL")


def _alive(job):
    pid = job.get("pid")
    if not isinstance(pid, int) or pid <= 0:
        return time.time() - float(job.get("started_at") or 0) < START_GRACE
    return _pid_exists(pid)


def _tail(path, count):
    try:
        with path.open("rb") as stream:
            stream.seek(max(0, path.stat().st_size - 16384))
            lines = stream.read(16384).decode("utf-8", errors="replace").splitlines()
    except OSError:
        return []
    return [line for line in lines if line.strip()][-count:]


def read_job(root):
    """The latest update job, or None. A job whose process vanished reads as failed."""
    try:
        job = json.loads((root / JOB).read_text(encoding="utf-8-sig"))
    except (OSError, ValueError):
        return None
    if not isinstance(job, dict) or job.get("state") not in ("running", "done", "failed"):
        return None
    if job["state"] == "running" and not _alive(job):
        job.update(state="failed", error=job.get("error") or "The update stopped before it finished.")
    if job["state"] == "failed":
        job["log"] = _tail(root / LOG, 20)
    return job


def _update_job(root, **fields):
    job = read_job(root) or {}
    job.pop("log", None)
    release._atomic_json(root / JOB, {**job, **fields})


def _start(root, action, name, candidate):
    """Record and launch one job. A running job is never replaced."""
    with release.locked(root / "job"):
        current = read_job(root)
        if current is not None:
            if current["state"] == "running":
                return current
            if action == "stage" and current["build"] == candidate.build:
                if current["state"] == "done" and release._read_selection(root)["current"] == candidate.build:
                    return current
                if (current["state"] == "failed"
                        and time.time() - current.get("finished_at", current["started_at"]) < STAGE_RETRY_DELAY):
                    return current
        run_id = str(time.time_ns())
        job = {"action": action, "channel": name, "build": candidate.build, "commit": candidate.commit,
               "run_id": run_id,
               "state": "running", "pid": None, "started_at": time.time(), "error": None}
        release._atomic_json(root / JOB, job)
        try:
            _spawn(root, action, name, candidate.build, run_id)
        except _FAILURES as exc:
            job.update(state="failed", error=f"Could not start the update: {exc}", finished_at=time.time())
            release._atomic_json(root / JOB, job)
        return read_job(root) or job


def auto_stage(root, name, status):
    """Stage the release in the background, spacing out retries after failures."""
    build = status.get("available")
    if not build:
        return read_job(root)
    return _start(root, "stage", name, release.Release.parse(build, status["commit"]))


def _active_work():
    from hermes_cli.web_routers.update_wait import collect_update_active_work

    return collect_update_active_work()


def cutover_problem():
    """Why the one-shot cutover cannot run on this host, or None."""
    from hermes_cli import fork_runtime_services as services

    if sys.platform != "linux" or not locate_command("systemd-run").command:
        return ("One-click backend updates need the Linux systemd user services. Restart the backend "
                "with hermes fork-runtime run -- gateway run instead.")
    try:
        units = [services._snapshot(name) for name in services.UNITS]
    except _FAILURES as exc:
        return f"One-click backend updates need the Hermes gateway and dashboard user services: {exc}"
    stopped = [unit.name for unit in units if unit.state != "active"]
    if stopped:
        return f"Start {' and '.join(stopped)} before updating the backend."
    return services.preflight_apply(release.release_root().resolve())


def start_update(name, build):
    """POST /api/hermes/fork-runtime/update: begin the cutover to the release the check offers."""
    from hermes_cli.version_info import get_code_identity

    root = release.release_root().resolve()
    action = "cutover"
    try:
        job = read_job(root)
        if job is not None and job["state"] == "running":
            return _started(job, action, name, build)
        candidate = release._selected_release(root)
        if not candidate or candidate.build != build or candidate.is_beta != (name == "beta"):
            return {"ok": False, "message": "The selected backend release changed. Check again."}
        if get_code_identity().get("sha") == candidate.commit:
            return {"ok": False, "message": "The backend is already up to date."}
        if _active_work():
            return {"ok": False, "waiting": True, "message": WAITING}
        if reason := cutover_problem():
            return {"ok": False, "message": reason}
        return _started(_start(root, action, name, candidate), action, name, build)
    except _FAILURES as exc:
        return {"ok": False, "message": f"Could not start the backend update: {exc}"}


def _started(job, action, name, build):
    if (job["action"], job["channel"], job["build"]) != (action, name, build):
        return {"ok": False, "message": "Another backend update is in progress. Check again."}
    if job["state"] == "failed":
        return {"ok": False, "message": job["error"]}
    return {"ok": True, "build": build}


def _spawn(root, action, name, build, run_id):
    from hermes_cli._startup_fast import project_root_str
    from hermes_constants import get_hermes_home

    argv = [sys.executable, "-m", "hermes_cli.fork_runtime_update", str(root), action, name, build, run_id]
    log = root / LOG
    with log.open("wb") as output:
        output.write(f"\n=== {action} {build} {time.strftime('%Y-%m-%d %H:%M:%S')} ===\n".encode())
    if action == "cutover":
        systemd_run = locate_command("systemd-run").command
        if not systemd_run:
            raise ValueError("systemd-run is unavailable")
        # A transient unit leaves the gateway and dashboard cgroups, so stopping them cannot stop this.
        env = {**{key: os.environ[key] for key in _ENVIRONMENT if key in os.environ},
               "HERMES_HOME": str(get_hermes_home())}
        try:
            subprocess.run([*systemd_run, "--user", "--collect", "--quiet",
                            f"--unit=hermes-fork-{action}-{run_id}",
                            f"--working-directory={project_root_str()}",
                            "--property", f"StandardOutput=append:{log}", "--property", f"StandardError=append:{log}",
                            *(f"--setenv={key}={value}" for key, value in env.items()), "--", *argv],
                           stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True, timeout=15)
        except subprocess.CalledProcessError as exc:
            raise ValueError(exc.stderr.strip() or "systemd could not launch the cutover") from exc
        return
    with log.open("ab") as output:
        # detached-spawn: ok — finish staging across dashboard exit
        process = popen_detached(argv, cwd=project_root_str(), stdin=subprocess.DEVNULL, stdout=output,
                                 stderr=subprocess.STDOUT, env={**os.environ, "HERMES_HOME": str(get_hermes_home())})
    reap_in_background(process)


def _stage(root, name, build):
    candidate = release.latest(name)
    if candidate.build != build:
        raise ValueError("The release feed moved since the check. The next check downloads the new release.")
    selection = release._read_selection(root)
    print(f"Downloading and building {build}", flush=True)
    release.stage(root, candidate)
    if release.latest(name) != candidate:
        raise ValueError("The release feed moved while staging. The next check downloads the new release.")
    if selection["current"] != candidate.build:
        release.activate(root, candidate.build, expected_selection=selection)
    print(f"Selected {build}", flush=True)


def _systemctl(*args):
    command = locate_command("systemctl").command
    if not command:
        raise ValueError("systemctl is unavailable")
    print("systemctl --user " + " ".join(args), flush=True)
    subprocess.run([*command, "--user", *args], stdin=subprocess.DEVNULL, check=True, timeout=180)


def _verifies(change, build, timeout=VERIFY_TIMEOUT, interval=2.0):
    deadline = time.monotonic() + timeout
    while True:
        try:
            status = change("verify")
            if status["build"] == build and all(row["verified"] for row in status["services"].values()):
                return True
        except _FAILURES as exc:
            print(f"Verify: {exc}", flush=True)
        if time.monotonic() >= deadline:
            return False
        time.sleep(interval)


def _wait_for_idle(root):
    # Work can arrive between the request's check and the detached worker starting.
    if not _active_work():
        return
    _update_job(root, waiting=True)
    deadline = time.monotonic() + IDLE_TIMEOUT
    while _active_work():
        if time.monotonic() >= deadline:
            raise ValueError(WAITING)
        time.sleep(2)
    _update_job(root, waiting=False)


SWITCHING = "switching"
# Longest a cutover can legitimately hold the services down: idle wait + two stop budgets + verify.
SWITCHING_TTL = IDLE_TIMEOUT + 2 * 180 + VERIFY_TIMEOUT + 60


@contextmanager
def _deadman_hold(root):
    """Tell a host dead-man (``<root>/switching``) that the services are down on purpose.

    A dead-man that only sees failed health checks cannot tell a cutover's stop from a crash: on
    2026-12-15 it counted the cutover's own stop as three failures and switched releases underneath
    it. The marker names this pid and a deadline so a crashed cutover cannot silence it forever.
    """
    marker = root / SWITCHING
    release._atomic_json(marker, {"pid": os.getpid(), "until": time.time() + SWITCHING_TTL,
                                  "reason": "cutover"})
    try:
        yield
    finally:
        with contextlib.suppress(OSError):
            marker.unlink()


def _cutover(root, build):
    from hermes_cli import fork_runtime_services as services

    # Let the reply that started this job reach the desktop before its connection drops.
    time.sleep(1)
    with services.service_session(root, interactive=False) as change, contextlib.ExitStack() as hold:
        _wait_for_idle(root)
        if release._read_selection(root)["current"] != build:
            raise ValueError("The selected backend release changed. Check again.")
        # Refuse while everything is still running: apply's own journal check only runs once
        # both services are down, so failing there costs every session in flight.
        if reason := services.preflight_apply(root):
            raise ValueError(reason)
        hold.enter_context(_deadman_hold(root))  # from the stop until verified or restored
        try:
            _systemctl("stop", *services.UNITS)
            change("apply", build)
        except services.ServiceRestoreError:
            # The journal still owns the interrupted handoff. Starting either
            # service now could run a mismatched pair or hide it until reboot.
            raise
        except _FAILURES:
            _systemctl("start", *services.UNITS)
            raise
        try:
            _systemctl("start", *services.UNITS)
            if not _verifies(change, build):
                raise ValueError("The updated backend did not verify.")
        except _FAILURES as exc:
            print(f"{exc} Restoring the previous services.", flush=True)
            _systemctl("stop", *services.UNITS)
            change("rollback")
            _systemctl("start", *services.UNITS)
            raise ValueError(f"{exc} The previous services were restored and started.") from exc
        print(f"Both services run {build}", flush=True)


def run_job(root, action, name, build, run_id):
    with release.locked(root / "job"):
        job = read_job(root)
        if (not job or job["state"] != "running" or job["pid"] is not None
                or (job["action"], job["channel"], job["build"], job["run_id"]) != (action, name, build, run_id)):
            return 1
        _update_job(root, pid=os.getpid())
    try:
        if action == "stage":
            _stage(root, name, build)
        else:
            _cutover(root, build)
    except _FAILURES as exc:
        print(f"Failed: {exc}", flush=True)
        _update_job(root, state="failed", error=str(exc), finished_at=time.time())
        return 1
    _update_job(root, state="done", error=None, finished_at=time.time())
    return 0


def main(argv=None):
    root, action, name, build, run_id = argv if argv is not None else sys.argv[1:]
    if action not in ("stage", "cutover") or name not in release.FEEDS:
        raise SystemExit("usage: fork_runtime_update ROOT stage|cutover CHANNEL BUILD RUN_ID")
    return run_job(Path(root), action, name, build, run_id)


if __name__ == "__main__":
    sys.exit(main())
