"""The ``fleet`` terminal backend: a subagent's commands and file tools run on another of the owner's machines.

A task is bound to it (:func:`bind`) once the scheduler has placed its subagent; ``terminal.backend`` never names it.
Every command is one job of that machine's helper (``gateway/fleet``), which owns it: a dropped connection or a
restarted gateway leaves the job running, and its output is read on from the byte it had reached here.

Nothing of this host's environment travels: no variables, no sudo password, no synced credential files.
"""
from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
import logging
import os
import threading
import time
from typing import Any
import uuid

from agent.memory_provider import spawn_context_thread
from terminal_backends.environment import BaseEnvironment
from terminal_backends.sudo_askpass import fill_timeout_token

logger = logging.getLogger(__name__)

# How much longer than its own timeout a command is waited for: a machine that dropped off is either back or
# declared down by then (the scheduler takes 90 s), and the time it was away is not the command's.
_AWAY_GRACE_S = 180
_HUB_AWAY_S = 120.0  # the hub is part of the gateway: long enough for it to come back
_HUB_RETRY_S = 1.0
_WAIT_S = 5.0
_READ_BYTES = 256 * 1024
_STDIN_PART_BYTES = 3 * 1024 * 1024  # the helper takes 4 MiB with a job
_MACHINE_GONE_EXIT = 125
MACHINE_GONE = "[This machine stopped responding"
STOPPED_FOR_MOVE = "\n[The command was stopped: its machine is needed for something else. It may have run in part.]\n"

LEFT_BEHIND = "\n[This process was stopped: the work left its machine. `pwd` says where you are now.]\n"


@dataclass(frozen=True)
class FleetRoute:
    """Where a placed subagent works. *client* is a ``FleetClient``; *down* says the scheduler gave the machine up.

    *recover* finds another machine and says what the subagent must know about it; *step_aside* does so before a command
    when this machine is wanted for something else, else None; *must_stop* ends a running one for that; *ran* hears of
    every command."""

    client: Any
    host: str
    cwd: str
    label: str = ""
    down: Callable[[], bool] = lambda: False
    recover: Callable[[], tuple[FleetRoute, str]] | None = None
    step_aside: Callable[[], tuple[FleetRoute, str] | None] = lambda: None
    must_stop: Callable[[], bool] = lambda: False
    ran: Callable[[], None] = lambda: None


_routes: dict[str, FleetRoute] = {}
_routes_lock = threading.Lock()


def bind(task_id: str, route: FleetRoute, *, keep_environment: bool = False) -> None:
    """From now on the tools of *task_id* run on ``route.host``. Again with another route moves it there;
    *keep_environment* when its environment is itself making the move."""
    from tools.terminal_tool import (  # health: allow PLC0415 -- the tools layer imports the backends
        _qualify_task_key, record_session_cwd, register_task_env_overrides)
    from terminal_backends.lifecycle import cleanup_vm  # health: allow PLC0415 -- same cycle
    key = _qualify_task_key(task_id)
    with _routes_lock:
        moved = _routes.get(key)
        _routes[key] = route
    if moved is not None and moved != route and not keep_environment:
        cleanup_vm(task_id)  # the environment of the machine it left
    register_task_env_overrides(task_id, {"env_type": "fleet", "cwd": route.cwd})
    record_session_cwd(task_id, route.cwd)


def unbind(task_id: str) -> None:
    """The stay is over. The task stays bound to ``fleet``, so a late command is refused, never run on this host."""
    from tools.terminal_tool import _qualify_task_key  # health: allow PLC0415 -- the tools layer imports the backends
    from terminal_backends.lifecycle import cleanup_vm  # health: allow PLC0415 -- same cycle
    with _routes_lock:
        _routes.pop(_qualify_task_key(task_id), None)
    cleanup_vm(task_id)  # a continued subagent has the same id and must not find the machine it left


def local_again(task_id: str) -> None:
    """A continued subagent that gets no machine this time: its tools run on this host, like any other's."""
    from tools.terminal_tool import (  # health: allow PLC0415 -- the tools layer imports the backends
        _qualify_task_key, _task_env_overrides)
    key = _qualify_task_key(task_id)
    if (_task_env_overrides.get(key) or {}).get("env_type") == "fleet":
        _task_env_overrides.pop(key, None)


def ask_hub(call: Callable[..., Any], *args: Any, **given: Any) -> Any:
    """One client call that outlasts a short hub outage: the job runs on meanwhile, and every call is safe to repeat."""
    give_up = time.monotonic() + _HUB_AWAY_S
    while True:
        try:
            return call(*args, **given)
        except Exception as exc:  # health: allow BLE001 -- FleetError lives with the helper, which may not be installed
            if getattr(exc, "reason", None) != "hub_down" or time.monotonic() > give_up:
                raise
            time.sleep(_HUB_RETRY_S)


def forget(client: Any, job: str) -> None:
    """Its output was read to the end: the hub need not keep it."""
    try:
        client.forget(job)
    except Exception as exc:  # health: allow BLE001 -- only disk space is at stake
        logger.debug("fleet job %s: forget failed: %s", job, exc)


def _background(label: str) -> list:
    from terminal_backends.process_registry import process_registry  # health: allow PLC0415 -- it imports the backends
    return process_registry.running_where_env(lambda env: isinstance(env, FleetEnvironment) and env.route.label == label)


def background_groups(label: str) -> set[int]:
    """The process groups started with ``background=true`` that still run under *label*, on its machine."""
    return {session.pid for session in _background(label) if session.pid}


def end_background(label: str, run: Callable[[str], str] | None) -> None:
    """The work leaves the machine it had under *label*. A background process is no job of the helper, so it would go
    on there unseen. *run* is bash on that machine, None when it is gone."""
    from terminal_backends.process_registry import process_registry  # health: allow PLC0415 -- it imports the backends
    left = _background(label)
    groups = " ".join(f"-{session.pid}" for session in left if session.pid)
    try:
        if groups and run is not None:
            run(f"kill -TERM -- {groups} 2>/dev/null; kill -CONT -- {groups} 2>/dev/null; for _ in 1 2 3 4 5 6 7 8 9 10; do "
                f"kill -0 -- {groups} 2>/dev/null || exit 0; sleep 0.3; done; kill -KILL -- {groups} 2>/dev/null; true")
    except Exception as exc:  # health: allow BLE001 -- the work must come along whatever became of these
        logger.warning("fleet run %s: ending its background processes failed: %s", label, exc)
    for session in left:
        process_registry.settle_left_behind(session, LEFT_BEHIND)


class _Job:
    """One helper job behind the process interface: its output is pumped into a pipe as it arrives."""

    def __init__(self, route: FleetRoute, script: str, *, login: bool, timeout: float, stdin: bytes):
        self._route = route
        self._timeout = timeout
        self._returncode: int | None = None
        self._done = threading.Event()
        self._cancelled = threading.Event()
        self.id = uuid.uuid4().hex  # made before anything is sent: the same start sent twice is one job
        read_fd, self._write_fd = os.pipe()
        self.stdout = os.fdopen(read_fd, "r", encoding="utf-8", errors="replace")  # windows-footgun: ok -- a pipe, not a file
        spawn_context_thread(self._run, args=(script, login, stdin), name=f"fleet-job-{self.id[:8]}").start()

    @property
    def returncode(self) -> int | None:
        return self._returncode

    def poll(self) -> int | None:
        return self._returncode if self._done.is_set() else None

    def wait(self, timeout: float | None = None) -> int | None:
        self._done.wait(timeout)
        return self.poll()

    def kill(self) -> None:
        self._cancelled.set()
        spawn_context_thread(self._cancel, name=f"fleet-cancel-{self.id[:8]}").start()  # never hold up the caller for a machine that is away

    def _cancel(self) -> None:
        try:
            ask_hub(self._route.client.cancel, self.id)
        except Exception as exc:  # health: allow BLE001 -- it was never started, is over, or the hub is gone
            logger.debug("fleet job %s: cancel failed: %s", self.id, exc)

    def _run(self, script: str, login: bool, stdin: bytes) -> None:
        code = 1
        try:
            staged = self._stage(stdin) if len(stdin) > _STDIN_PART_BYTES else None
            if staged:
                script, stdin = f"exec 0< {staged} || exit $?\nrm -f -- {staged}\n{script}", b""
            self._start(self.id, script, login=login, stdin=stdin, timeout=self._timeout)
            if self._cancelled.is_set():
                self._cancel()
            code = self._follow()
        except BrokenPipeError:  # nobody reads any more: the command was stopped
            code = 130
        except Exception as exc:  # health: allow BLE001 -- FleetError by its reason; the agent must hear of any other too
            code = _MACHINE_GONE_EXIT
            self._say(f"\n[The command could not be followed on its machine: {exc}. It may have run in part.]\n")
        finally:
            self._returncode = code
            os.close(self._write_fd)
            self._done.set()

    def _start(self, job: str, script: str, *, login: bool, stdin: bytes, timeout: float) -> None:
        ask_hub(
            self._route.client.start, self._route.host, ["bash", *(["-l"] if login else []), "-c", script], job=job, stdin=stdin, merge=True,
            timeout=timeout, env={"LANG": "C.UTF-8", "TERM": "dumb"}, label=self._route.label)

    def _stage(self, data: bytes) -> str:
        """Input too large for one job, laid down as a file on the machine in parts."""
        path = f"/tmp/pantheon-stdin-{self.id}"  # no-tmp: ok — the other machine's temp dir
        for offset in range(0, len(data), _STDIN_PART_BYTES):
            part = uuid.uuid4().hex
            self._start(part, f"umask 077; cat >> {path}", login=False, stdin=data[offset:offset + _STDIN_PART_BYTES],
                        timeout=60)
            job = ask_hub(self._route.client.wait, part, 60 + _AWAY_GRACE_S)
            if job["final"]:
                forget(self._route.client, part)
            if job["state"] != "exited" or job["code"] != 0:
                raise RuntimeError("its input could not be sent")
        return path

    def _say(self, text: str) -> None:
        try:
            os.write(self._write_fd, text.encode())
        except OSError:
            pass

    def _follow(self) -> int:
        client, seen = self._route.client, 0
        while True:
            job = ask_hub(client.wait, self.id, _WAIT_S, after={"out": seen, "err": 0})
            while chunk := ask_hub(client.read, self.id, "out", seen, _READ_BYTES):
                seen += len(chunk)
                view = memoryview(chunk)
                while view:
                    view = view[os.write(self._write_fd, view):]
            if job["final"] and seen >= job["out"]:
                forget(client, self.id)
                return self._ended(job)
            if job["host_connected"] and self._route.must_stop():
                self._say(STOPPED_FOR_MOVE)
                return _MACHINE_GONE_EXIT
            if not job["host_connected"] and self._route.down():
                client.abandon(self.id)  # if the machine returns, it must not go on changing files nobody follows
                self._say(f"\n{MACHINE_GONE} while the command ran. It may have run in part.]\n")
                return _MACHINE_GONE_EXIT

    def _ended(self, job: dict) -> int:
        state, reason = job["state"], job.get("reason")
        if state == "exited":
            return job["code"] if job["code"] is not None else 128 + int(job["signal"] or 0)
        if state == "cancelled":
            if self._cancelled.is_set():
                return 130
            self._say(STOPPED_FOR_MOVE)
            return _MACHINE_GONE_EXIT
        if state == "limit" and reason == "timeout":
            self._say(f"\n[Command timed out after {self._timeout:g}s]")
            return 124
        if state in ("rejected", "failed"):
            self._say(f"\n[The command did not run: the machine refused it ({reason}).]\n")
            return 126
        if state == "limit":
            self._say(f"\n[The command was stopped: it passed the machine's {reason} limit.]\n")
            return 137
        self._say(f"\n{MACHINE_GONE} while the command ran ({reason or state}). It may have run in part.]\n")
        return _MACHINE_GONE_EXIT


class FleetEnvironment(BaseEnvironment):
    _stdin_mode = "payload"
    is_local = False
    uses_host_filesystem = False
    cleanup_stops_processes = False
    persistent_kernels = False  # the helper ends what a job leaves in its group, and a kernel could not move along
    _snapshot_timeout = 60

    def __init__(self, route: FleetRoute, cwd: str, timeout: int):
        self.route = route
        self._moving = threading.Lock()
        super().__init__(cwd=cwd or route.cwd, timeout=timeout)
        self.init_session()

    def _run_bash(self, cmd_string: str, *, login: bool = False, timeout: int = 120, stdin_data: str | None = None):
        own = timeout - _AWAY_GRACE_S if timeout > _AWAY_GRACE_S else timeout
        return _Job(self.route, cmd_string, login=login, timeout=own,
                    stdin=(stdin_data or "").encode("utf-8", "surrogateescape"))

    def execute(self, command: str, cwd: str = "", *, timeout: int | None = None, **given: Any) -> dict:
        """The command's own timeout is kept by its machine, which does not stop counting when the connection
        drops; here it is waited for longer, so a drop never ends work that is still going on."""
        own = int(timeout or self.timeout)
        meant_for = self.route
        with self._moving:
            note = self._move_if_gone() or self._move(self.route.step_aside) or self._moved_since(meant_for)
        if note:
            return {"output": f"{note}\n[The command was not run. Run it again if it still applies.]",
                    "returncode": _MACHINE_GONE_EXIT}
        result = super().execute(fill_timeout_token(command, own), cwd, timeout=own + _AWAY_GRACE_S, **given)
        if result.get("returncode") == 124 and f"[Command timed out after {own}s]" in result.get("output", ""):
            result["hermes_timed_out"] = True
        if result.get("returncode") == _MACHINE_GONE_EXIT:
            with self._moving:
                note = self._move_if_gone() or self._moved_since(meant_for)
                result["output"] = f"{result.get('output', '')}\n{note}"
        else:
            self.route.ran()
        return result

    def _moved_since(self, route: FleetRoute) -> str:
        """For a command sent side by side with the one that made the move: its folder is on the machine that was left."""
        return "" if self.route is route else f"[You now work on another machine, in {self.route.cwd}.]"

    def _move_if_gone(self) -> str:
        return self._move(self.route.recover) if self.route.recover is not None and self.route.down() else ""

    def _move(self, find: Callable[[], tuple[FleetRoute, str] | None]) -> str:
        """Go on from another machine. The cut-off command is not repeated: only the subagent knows if it may be."""
        try:
            found = find()
            if found is None:
                return ""
            self.route, note = found
        except Exception as exc:  # health: allow BLE001 -- the subagent is told, and its next command tries again
            return f"[No other machine could take over yet: {exc}]"
        self.cwd = self.route.cwd
        self.init_session()
        return note

    def _prepare_command(self, command: str) -> tuple[str, str | None]:
        """Sent as written: the base class would add this host's sudo password."""
        return command, None

    def cleanup(self) -> None:
        """Nothing to stop: the helper owns the jobs, and the worktree is brought home by its subagent's end."""


def build_fleet_environment(*, cwd: str, timeout: int, task_id: str) -> FleetEnvironment:
    """The environment for a placed task. Refuses when it has no route: it must never run here instead."""
    with _routes_lock:
        route = _routes.get(task_id)
    if route is None:
        raise ValueError("This subagent's machine is not known any more (no fleet route for its task).")
    return FleetEnvironment(route, route.cwd if not cwd or cwd == "~" else cwd, timeout)
