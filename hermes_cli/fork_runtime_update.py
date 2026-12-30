"""The desktop's one-button backend update.

A release the check detects is staged and selected in the background (what ``fork-runtime
apply`` does). The Update backend button then runs a one-shot cutover of the two Linux user
services: stop them, point both at the selected release, start them, verify the running
build and roll back when it does not verify. The cutover runs in a transient systemd
unit, so stopping the gateway and dashboard leaves the restart worker running.

Force update is the same cutover without the wait. It records every running thread first, cuts them
as a restart (so the gateway continues each one, exactly once), proves the new version answers a real
client, and puts the old version back when it does not. A release, migration or system install that is
running is never cut: the worker gives it ``PROTECTED_TIMEOUT`` to finish, then changes nothing.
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
from hermes_cli import backend_update_status as update_status
from hermes_cli import fork_runtime_release as release
from hermes_cli._subprocess_compat import popen_detached, reap_in_background
from hermes_platform.resolver import locate_command
from terminal_backends.local import build_subprocess_env

JOB = "update-job.json"
LOG = "update-job.log"
# Held by the worker for its whole run. The OS drops it when the worker exits, however it exits.
RUN_LOCK = "run.lock"
WAITING = "Waiting for active work to finish"
# A job that has not recorded its own pid yet is still starting.
START_GRACE = 30
VERIFY_TIMEOUT = 120
PROTECTED_TIMEOUT = 600
# How long the new backend has to admit the continuations it owes, counted from when it is healthy.
RESUME_TIMEOUT = 60
IDLE_TIMEOUT = 120
STAGE_RETRY_DELAY = 60
_FAILURES = (OSError, ValueError, KeyError, TypeError, httpx.HTTPError, subprocess.SubprocessError)
# The transient unit starts from the user manager's environment, not this process's.
_ENVIRONMENT = ("PATH", "HOME", "LANG", "LC_ALL", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "SSL_CERT_FILE", "SSL_CERT_DIR",
                "HERMES_FORK_CHANNEL")


class WorkerRunning(Exception):
    """A live worker holds the run lock."""


def _unlock(stream):
    if sys.platform == "win32":
        import msvcrt

        stream.seek(0)
        msvcrt.locking(stream.fileno(), msvcrt.LK_UNLCK, 1)
    else:
        import fcntl

        fcntl.flock(stream, fcntl.LOCK_UN)


def _try_lock(stream):
    """Take an exclusive lock on ``stream`` without waiting. False when another holder has it."""
    if sys.platform == "win32":
        import msvcrt

        stream.seek(0)
        try:
            msvcrt.locking(stream.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError:
            return False
        return True
    import fcntl

    try:
        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    return True


@contextmanager
def _run_lock(root):
    """Hold the job's run lock for a worker's lifetime, or raise if a live worker holds it."""
    path = root / "job" / RUN_LOCK
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with path.open("a+b") as stream:
        if not _try_lock(stream):
            raise WorkerRunning
        try:
            yield  # the OS also releases it if the process dies
        finally:
            _unlock(stream)


def _run_lock_held(root):
    """True while a live worker holds the run lock. Probing never removes or breaks it."""
    path = root / "job" / RUN_LOCK
    try:
        stream = path.open("a+b")
    except OSError:
        return False
    with stream:
        if not _try_lock(stream):
            return True
        # Acquiring proves there is no holder; give the probe straight back.
        _unlock(stream)
        return False


def _alive(job, root):
    pid = job.get("pid")
    if not isinstance(pid, int) or pid <= 0:
        return time.time() - float(job.get("started_at") or 0) < START_GRACE
    if job.get("run_lock"):
        # A recorded pid alone outlives its worker: after a reboot, container restart or pid
        # wrap another process can own it, which left updates "in progress" forever. The OS
        # lock is released whenever the worker exits, so it is the authority for these jobs.
        return _run_lock_held(root)
    # Jobs started before the run lock existed can only be judged by their pid.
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
    if job["state"] == "running" and not _alive(job, root):
        job.update(state="failed", error=job.get("error") or "The update stopped before it finished.")
    if job["state"] == "failed":
        job["log"] = _tail(root / LOG, 20)
    return job


def _update_job(root, **fields):
    job = read_job(root) or {}
    job.pop("log", None)
    release._atomic_json(root / JOB, {**job, **fields})


def _start(root, action, name, candidate, *, requested=False, force=False):
    """Record and launch one job. A running job is never replaced.

    ``requested`` is a click: it stages again at once instead of waiting out a failure's delay.
    """
    with release.locked(root / "job"):
        current = read_job(root)
        if current is not None:
            if current["state"] == "running":
                return current
            if action == "stage" and current["build"] == candidate.build and not requested:
                if current["state"] == "done" and release._read_selection(root)["current"] == candidate.build:
                    return current
                if (current["state"] == "failed"
                        and time.time() - current.get("finished_at", current["started_at"]) < STAGE_RETRY_DELAY):
                    return current
        run_id = str(time.time_ns())
        job = {"action": action, "channel": name, "build": candidate.build, "commit": candidate.commit,
               "run_id": run_id, "run_lock": True,
               "state": "running", "pid": None, "started_at": time.time(), "error": None}
        if force:
            job["force"] = True
        if action == "stage":
            # The stage the worker has reached: downloading, then installing (see _stage).
            job["phase"] = "downloading"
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


def _describe(work):
    """Short lines naming the work a restart would interrupt, for the desktop to show."""
    lines = []
    for unit in work[:8]:
        unit = unit if isinstance(unit, dict) else {}
        title = str(unit.get("title") or "").strip()
        kind = str(unit.get("kind") or "work").replace("_", " ")
        lines.append(f"{title} ({kind})" if title else f"Running {kind}")
    if len(work) > 8:
        lines.append(f"…and {len(work) - 8} more")
    return lines


def start_stage(name, build):
    """POST /api/hermes/fork-runtime/stage: download and install the release Update backend checked.

    The channel is resolved again here, so a release published after the check is reported as
    ``moved`` instead of staging the stale one. Nothing restarts: the result is Restart needed.
    """
    from hermes_cli.version_info import get_code_identity

    root = release.release_root().resolve()
    try:
        job = read_job(root)
        if job is not None and job["state"] == "running":
            return _started(job, "stage", name, build)
        try:
            newest = release.latest(name)
        except _FAILURES as exc:
            return {"ok": False, "check_failed": True, "message": f"Could not check Pantheon {name}: {exc}"}
        if newest.build != build:
            return {"ok": False, "moved": True, "build": newest.build,
                    "message": "A newer backend release was published. Checking again."}
        if get_code_identity().get("sha") == newest.commit:
            return {"ok": False, "current": True, "message": "The backend is already up to date."}
        selected = release._selected_release(root)
        if selected == newest:
            return {"ok": True, "build": build}  # already staged and selected: Restart needed
        return _started(_start(root, "stage", name, newest, requested=True), "stage", name, build)
    except _FAILURES as exc:
        return {"ok": False, "message": f"Could not start the backend download: {exc}"}


def cutover_problem():
    """Why the one-shot cutover cannot run on this host, or None."""
    from hermes_cli import fork_runtime_services as services

    if sys.platform != "linux" or not locate_command("systemd-run").command:
        return ("One-click backend updates need the Linux systemd user services. Restart the backend "
                "with pantheon fork-runtime run -- gateway run instead.")
    try:
        units = [services._snapshot(name) for name in services.UNITS]
    except _FAILURES as exc:
        return f"One-click backend updates need the Hermes gateway and dashboard user services: {exc}"
    stopped = [unit.name for unit in units if unit.state != "active"]
    if stopped:
        return f"Start {' and '.join(stopped)} before updating the backend."
    return services.preflight_apply(release.release_root().resolve())


def start_update(name, build, force=False):
    """POST /api/hermes/fork-runtime/update: begin the cutover to the release the check offers.

    ``force`` is a person's confirmed Force update: running threads are cut and continued afterwards.
    """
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
        # Resolve the channel again instead of trusting the check the button was drawn from:
        # a newer release must be staged first, and an unreadable feed cuts nothing over.
        if _superseded(candidate, release.latest(name)):
            return {"ok": False, "moved": True,
                    "message": "A newer backend release was published. It downloads on the next check."}
        if not force and (work := _active_work()):
            # Never restart over live work: say what is running and let the desktop wait or cancel.
            return {"ok": False, "waiting": True, "message": WAITING, "active": _describe(work)}
        if reason := cutover_problem():
            return {"ok": False, "message": reason}
        return _started(_start(root, action, name, candidate, force=force), action, name, build)
    except _FAILURES as exc:
        return {"ok": False, "message": f"Could not start the backend update: {exc}"}


def newest_staged(root):
    """The most recently staged release that is ready to run, or None. Staging does not select it."""
    found = []
    for receipt in (root / "releases").glob("*/verified.json"):
        with contextlib.suppress(*_FAILURES):
            record = json.loads(receipt.read_text(encoding="utf-8-sig"))
            candidate = release.Release.parse(record["build"], record["commit"])
            if candidate.build == receipt.parent.name:
                found.append((receipt.stat().st_mtime, candidate))
    return max(found, key=lambda entry: entry[0])[1] if found else None


def running_commit():
    """The commit the gateway runs. This process may be another install's command line."""
    from hermes_cli.version_info import get_code_identity

    return release._running_gateway_identity().get("sha") or get_code_identity().get("sha")


def start_switch():
    """Switch to the newest staged release now: running threads are cut and continued afterwards.

    ``{"ok", "before", "build", "message"}``; ``current`` when there is nothing newer to switch to.
    """
    root, before = release.release_root().resolve(), running_commit()
    answer = {"ok": False, "before": before, "build": None}
    try:
        job = read_job(root)
        if job is not None and job["state"] == "running":
            return {**answer, "message": "Another backend update is in progress."}
        candidate = newest_staged(root)
        if candidate is None or candidate.commit == before:
            return {**answer, "current": True, "message": "The backend already runs the newest staged build."}
        answer["build"] = candidate.build
        if reason := cutover_problem():
            return {**answer, "message": reason}
        # The cutover only switches to the selected release.
        release.activate(root, candidate.build)
        name = "beta" if candidate.is_beta else "stable"
        started = _started(_start(root, "cutover", name, candidate, force=True), "cutover", name, candidate.build)
        return {**answer, **started}
    except _FAILURES as exc:
        return {**answer, "message": f"Could not start the switch: {exc}"}


def _superseded(selected, newest):
    """True when the feed now offers a release that should replace the staged one."""
    if newest == selected:
        return False
    if selected.is_beta or newest.is_beta:
        return True
    # Stable may hold a newer explicitly selected build than its manifest; only newer wins.
    return newest.build[:13] > selected.build[:13]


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
                                 stderr=subprocess.STDOUT, env=build_subprocess_env(scrub_secrets=False, extra={"HERMES_HOME": str(get_hermes_home())}))
    reap_in_background(process)


def _stage(root, name, build):
    candidate = release.latest(name)
    if candidate.build != build:
        raise ValueError("The release feed moved since the check. Check again to download the new release.")
    selection = release._read_selection(root)
    print(f"Downloading and building {build}", flush=True)

    def reached(phase):
        print(phase.capitalize(), flush=True)
        _update_job(root, phase=phase)

    release.stage(root, candidate, on_phase=reached)
    if release.latest(name) != candidate:
        raise ValueError("The release feed moved while staging. Check again to download the new release.")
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


class CutoverError(ValueError):
    """A cutover failure with the status contract's error code."""

    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def _wait_for_idle(root, report):
    # Work can arrive between the request's check and the detached worker starting.
    if not _active_work():
        return
    _update_job(root, waiting=True)
    deadline = time.monotonic() + IDLE_TIMEOUT
    while work := _active_work():
        report.step("waiting", detail=f"{len(work)} still running")
        if time.monotonic() >= deadline:
            raise CutoverError("busy_timeout", WAITING)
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


def _gateway_home():
    from hermes_constants import get_default_hermes_root

    return get_default_hermes_root()


def _clear_of_protected_steps(root, report, step, homes):
    """Return once no running thread is inside a step a cut would damage; refuse after the time limit."""
    from hermes_cli import force_update_record as record

    deadline, told = time.monotonic() + PROTECTED_TIMEOUT, None
    while held := record.holding([thread for home in homes for thread in record.running_threads(home)]):
        if held != told:
            print(f"Holding: {'; '.join(held)}", flush=True)
            told = held
        _update_job(root, waiting=True, holding=held)
        # The public status never names a chat; the signed-in check's job does.
        report.step(step, detail=f"{len(held)} release, migration or install still finishing",
                    limit=PROTECTED_TIMEOUT + 60)
        if time.monotonic() >= deadline:
            raise CutoverError("protected", f"{'. '.join(held)}. Nothing was stopped.")
        time.sleep(2)
    _update_job(root, waiting=False, holding=[])


def _cut_threads(home):
    """Ask the gateway for its own forced restart, so each turn is cut as a restart and nothing drains.
    ``systemctl stop`` follows at once, which keeps systemd from starting the old version again. A gateway
    that does not answer is stopped by that alone; the force mark still has its turns continued."""
    from gateway.control_socket import pause_gateway_for_update

    answer = pause_gateway_for_update(home, timeout=10, force=True)
    print(f"Forced stop: {'accepted' if answer and answer.get('pausing') else answer}", flush=True)


async def _client_answers(home, commit):
    from hermes_cli.gateway_client import connect_gateway
    from hermes_cli.gateway_runtime import discover_gateway_endpoint

    # Dial the owner that is already there: a client's default would start a gateway of its own.
    found = discover_gateway_endpoint(home)
    if found.state != "ready" or found.endpoint is None:
        raise ValueError(f"The gateway is {found.state}")
    if commit and found.endpoint.code_sha and found.endpoint.code_sha != commit:
        raise ValueError(f"The gateway runs {found.endpoint.code_sha}, not {commit}")
    async with connect_gateway(endpoint=found.endpoint) as client:
        await client.rpc("runtime.describe")
        await client.rpc("session.list", limit=1)


def _serves(home, commit=None, timeout=VERIFY_TIMEOUT, interval=2.0):
    """True once a real client can connect to the gateway, on *commit*, and read from it."""
    import asyncio

    deadline = time.monotonic() + timeout
    while True:
        try:
            asyncio.run(asyncio.wait_for(_client_answers(home, commit), 30))
            return True
        except (*_FAILURES, TimeoutError) as exc:
            print(f"Client check: {exc or type(exc).__name__}", flush=True)
        if time.monotonic() >= deadline:
            return False
        time.sleep(interval)


def _runs_todays_config(root, build):
    """Why release *build* cannot run a turn with the current settings, or None. Asked before anything stops."""
    directory = root / "releases" / build
    script = directory / "source/scripts/fork-runtime/release_preflight.py"
    if not script.is_file():
        return None
    try:
        # Its exit status repeats the verdict it prints, so a refusal is not an error here.
        done = subprocess.run([str(directory / "venv/bin/python"), "-I", str(script)], stdin=subprocess.DEVNULL,
                              capture_output=True, text=True, timeout=120, cwd=directory, check=False)
        verdict = json.loads(done.stdout.strip().splitlines()[-1])
    except (OSError, ValueError, IndexError, subprocess.SubprocessError) as exc:
        print(f"Settings check gave no verdict: {exc}", flush=True)
        return None  # a slow host is no evidence against the release; the client check still decides
    return None if verdict.get("ok") else f"The new version can't run the current settings: {verdict}"


class _Forced:
    """One forced update's record and mark, from just before the stop until its threads are accounted for."""

    def __init__(self, root, build, run_id, report):
        from hermes_cli.web_routers.update_wait import _candidate_gateway_homes

        self.root, self.build, self.run_id, self.report = root, build, run_id, report
        self.home, self.homes, self.record = _gateway_home(), _candidate_gateway_homes(), None
        selected = release._selected_release(root)
        self.commit = selected.commit if selected else None

    def stop(self):
        """Write down what is running, then cut it."""
        from gateway import force_update
        from hermes_cli import force_update_record as record

        self.record = record.collect(self.homes, previous=running_commit(), target=self.build,
                                     work=_active_work())
        path = record.save(self.root, self.run_id, self.record)
        print(f"Recorded {len(self.record['threads'])} running threads in {path}", flush=True)
        self.report.note(threads_stopped=len(self.record["threads"]))
        force_update.begin(self.run_id, SWITCHING_TTL + RESUME_TIMEOUT, home=self.home)
        _cut_threads(self.home)

    def settle(self, *, rolled_back):
        """Wait for the running backend to continue the recorded threads, and publish what happened."""
        from gateway import force_update
        from hermes_cli import force_update_record as record

        if self.record is None:
            return
        deadline = time.monotonic() + RESUME_TIMEOUT
        while True:
            threads = record.outcomes(self.record["threads"])
            if all(t["state"] in ("continued", "finished") for t in threads) or time.monotonic() >= deadline:
                break
            time.sleep(1)
        force_update.end(self.run_id, home=self.home)
        record.save(self.root, self.run_id, {**self.record, "threads": threads, "rolled_back": rolled_back,
                                             "finished_at": time.time()})
        names = {state: [record.label(t) for t in threads if t["state"] == state]
                 for state in ("continued", "finished", "pending", "not_continued")}
        print(f"Threads: {json.dumps(names)}", flush=True)
        self.report.note(threads_continued=len(names["continued"]))
        _update_job(self.root, result={
            "previous": self.record["previous"], "rolled_back": rolled_back, "continued": names["continued"],
            "finished": names["finished"], "not_continued": names["pending"] + names["not_continued"],
            "routines_stopped": [str(unit.get("title") or "Routine") for unit in self.record["other_work"]
                                 if unit.get("kind") == "cron"]})


def _cutover(root, build):
    from hermes_cli import fork_runtime_services as services

    job = read_job(root) or {}
    force = bool(job.get("force"))
    report = update_status.Run(root).begin(build, running_commit(), forced=force)
    try:
        _switch_services(root, build, report, _Forced(root, build, job["run_id"], report) if force else None)
    except BaseException as exc:
        if isinstance(exc, services.ServiceRestoreError):
            report.finish("failed", "restore_failed")
        else:
            report.finish("failed", exc.code if isinstance(exc, CutoverError) else None)
        raise
    report.finish("succeeded")


def _switch_services(root, build, report, forced=None):
    from hermes_cli import fork_runtime_services as services

    # Let the reply that started this job reach the desktop before its connection drops.
    time.sleep(1)
    with services.service_session(root, interactive=False) as change, contextlib.ExitStack() as hold:
        if forced:
            _clear_of_protected_steps(root, report, "waiting", forced.homes)
        else:
            _wait_for_idle(root, report)
        report.step("checking")
        if release._read_selection(root)["current"] != build:
            raise ValueError("The selected backend release changed. Check again.")
        # Refuse while everything is still running: apply's own journal check only runs once
        # both services are down, so failing there costs every session in flight.
        if reason := services.preflight_apply(root):
            raise CutoverError("incompatible", reason)
        if forced:
            if reason := _runs_todays_config(root, build):
                raise CutoverError("incompatible", reason)
            # The checks above take a while; a release may have started meanwhile.
            _clear_of_protected_steps(root, report, "checking", forced.homes)
        hold.enter_context(_deadman_hold(root))  # from the stop until verified or restored
        report.step("stopping")
        try:
            if forced:
                forced.stop()
            _systemctl("stop", *services.UNITS)
            change("apply", build)
        except services.ServiceRestoreError:
            # The journal still owns the interrupted handoff. Starting either
            # service now could run a mismatched pair or hide it until reboot.
            raise
        except _FAILURES:
            _systemctl("start", *services.UNITS)
            if forced:
                forced.settle(rolled_back=True)
            raise
        report.step("starting")
        try:
            _systemctl("start", *services.UNITS)
            report.step("verifying")
            if not _verifies(change, build) or (forced and not _serves(forced.home, forced.commit)):
                raise ValueError("The updated backend did not verify.")
        except _FAILURES as exc:
            print(f"{exc} Restoring the previous services.", flush=True)
            report.step("restoring", code="unhealthy")
            try:
                if forced:
                    # The new version may already be continuing threads; they are cut and continued again.
                    _cut_threads(forced.home)
                _systemctl("stop", *services.UNITS)
                change("rollback")
                _systemctl("start", *services.UNITS)
                if forced and not _serves(forced.home):
                    raise ValueError("The previous version does not answer either.")
            except _FAILURES as failure:
                raise CutoverError("restore_failed", f"{exc} Restoring failed too: {failure}") from failure
            if forced:
                forced.settle(rolled_back=True)
            raise CutoverError("unhealthy", f"{exc} The previous services were restored and started.") from exc
        if forced:
            forced.settle(rolled_back=False)
        print(f"Both services run {build}", flush=True)


def run_job(root, action, name, build, run_id):
    try:
        with _run_lock(root):
            with release.locked(root / "job"):
                job = read_job(root)
                if (not job or job["state"] != "running" or job["pid"] is not None
                        or (job["action"], job["channel"], job["build"], job["run_id"])
                        != (action, name, build, run_id)):
                    return 1
                # Claimed under both locks: from here the held run lock proves this worker lives.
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
    except WorkerRunning:
        # A live worker already holds the run lock; never run a second one beside it.
        return 1


def main(argv=None):
    root, action, name, build, run_id = argv if argv is not None else sys.argv[1:]
    if action not in ("stage", "cutover") or name not in release.FEEDS:
        raise SystemExit("usage: fork_runtime_update ROOT stage|cutover CHANNEL BUILD RUN_ID")
    return run_job(Path(root), action, name, build, run_id)


if __name__ == "__main__":
    sys.exit(main())
