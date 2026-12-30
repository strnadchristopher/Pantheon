"""One subagent's stay on another machine: placed by the scheduler, moved when that machine dies, brought home at its end.

The subagent's loop and its model login stay on this host; only its commands and file tools go. It holds one placement
for its whole life, so many short jobs belong to it. The placement is ``repeat_safe`` because the loop survives the
machine: a new machine gets the last snapshot of the tree, and a command that was cut off is reported, never re-run.
"""
from __future__ import annotations

from collections.abc import Callable
import contextvars
from importlib import import_module
import logging
import threading
import time
from typing import Any
import uuid

from agent.subagents import remote_worktree
from terminal_backends.fleet import FleetRoute, ask_hub, background_groups, bind, end_background, forget, unbind

logger = logging.getLogger(__name__)

_POLL_S = 2.0
_SNAPSHOT_EVERY_S = 60.0
_CHECK_IN_EVERY_S = 5.0  # often enough to freeze background processes before the scheduler's 60 s are over
_FINISH_S = 30.0  # the scheduler pauses this machine's jobs 60 s after it wants it back
_SCRIPT_TIMEOUT_S = 300
_PLACED = ("reserved", "running", "paused")


class PlacementCancelled(RuntimeError):
    """The subagent was stopped while it waited for a machine."""


def scheduler() -> Any:
    return import_module("plugins.compute-scheduler.placement")


class RemoteStay:
    def __init__(self, subagent_id: str, task_id: str, title: str, parent_cwd: str | None, *,
                 owner: str | None = None, cancelled: Callable[[], bool] = lambda: False,
                 resumed: bool = False, placement: Any = None, client: Any = None):
        self.id, self.task_id, self._title, self._owner = subagent_id, task_id, title, owner
        self._parent_cwd, self._cancelled = parent_cwd, cancelled
        self._scheduler = placement or scheduler()
        self._client = client or self._scheduler.fleet()
        self._place: Any = None
        self.tree: remote_worktree.RemoteWorktree | None = None
        self._kept: remote_worktree.Snapshot | None = None
        self._kept_at = 0.0
        self._snapshotting = threading.Lock()
        self._resumed = resumed
        self._over = threading.Event()
        self._ending = threading.Event()  # no move begins any more
        self._arriving = threading.Lock()  # held while the work goes from one machine to the next
        self._leaving = False  # the placement is on another machine, the work still on this one
        self._wanted_since: float | None = None
        self._deciding = threading.Lock()
        self._frozen: set[int] = set()  # background process groups stopped while this machine is wanted
        self._freezing = threading.Lock()

    # ── placement ──

    def begin(self) -> FleetRoute | None:
        """Wait for a machine and prepare it. None: the scheduler chose this host, so the tools stay local."""
        self._place = self._wait_for_place()
        self._in_background(self._check_in, "fleet-place")
        if self._place.ssh is None:
            return None
        try:
            route = self._settle_in()
        except BaseException:
            self._over.set()
            self._scheduler.release(self.id, "could not be prepared")
            raise
        bind(self.task_id, route)
        return route

    def _in_background(self, work: Callable[..., None], name: str, *args: Any) -> None:
        """In this profile's context: the scheduler's file is the profile's."""
        threading.Thread(target=contextvars.copy_context().run, args=(work, *args), name=f"{name}-{self.id}",
                         daemon=True).start()

    def _check_in(self) -> None:
        """A subagent can think for longer than the scheduler waits for a sign of its owner, or while its machine is
        wanted for something else."""
        wanted_since = None
        while not self._over.wait(_CHECK_IN_EVERY_S):
            try:
                wanted = self._scheduler.status(self.id).leave or self._leaving
                wanted_since = (wanted_since or time.monotonic()) if wanted else None
                self._freeze_background(wanted_since is not None and time.monotonic() - wanted_since >= _FINISH_S)
            except Exception as exc:  # health: allow BLE001 -- one missed check-in is harmless; the next one follows
                logger.warning("subagent %s: checking in with the scheduler failed: %s", self.id, exc)

    def _freeze_background(self, wanted: bool) -> None:
        """The scheduler pauses the helper's jobs only, and a background process is none. Stop them while this machine
        is *wanted*, those that began since the last look too, and let them go on afterwards."""
        with self._freezing:
            if self._place.ssh is None or self._over.is_set():
                return
            groups = background_groups(self._place.run)
            self._frozen &= groups
            change = groups - self._frozen if wanted else self._frozen
            if not change:
                return
            listed = " ".join(f"-{group}" for group in sorted(change))
            # Without a label: the scheduler must not pause the very job that stops the others.
            self._run(f"kill -{'STOP' if wanted else 'CONT'} -- {listed} 2>/dev/null; true", label="")
            self._frozen = groups if wanted else set()

    def _end_background(self, run: Callable[[str], str] | None) -> None:
        with self._freezing:
            end_background(self._place.run, run)
            self._frozen = set()

    def _wait_for_place(self) -> Any:
        place = self._scheduler.request({
            "id": self.id, "kind": "agent", "title": self._title[:120], "owner": self._owner, "repeat_safe": True})
        while True:
            self._refuse_when_ending()
            if self._cancelled():
                self._scheduler.release(self.id, "stopped")
                raise PlacementCancelled("stopped while waiting for a machine")
            if place.state in _PLACED and self._scheduler.started(self.id):
                return place
            time.sleep(_POLL_S)
            place = self._scheduler.status(self.id)
            if place.state in ("lost", "ended"):
                raise RuntimeError(f"no machine took this subagent: {place.why}")

    def _settle_in(self) -> FleetRoute:
        place = self._place
        self.tree = remote_worktree.plan(self._parent_cwd, place.ssh, self.id)
        if self.tree is None:
            cwd = self._run(f'mkdir -p "$HOME"/.pantheon-fleet/work/{self.id} && cd "$HOME"/.pantheon-fleet/work/{self.id}'
                            " && pwd -P").strip().splitlines()[-1]
        else:
            if self._resumed and self._kept is None:  # continued: from what its last run brought home
                self._kept = remote_worktree.last_home(self.tree)
            cwd = remote_worktree.prepare(self.tree, self._run, start=self._kept)
        return FleetRoute(self._client, place.host, cwd, label=place.run, down=self._down, recover=self._recover,
                          step_aside=self._step_aside, must_stop=self._must_stop, ran=self._ran)

    def _down(self) -> bool:
        """The scheduler gave this run up. A machine that is only away keeps its run, and the call keeps waiting."""
        now = self._scheduler.status(self.id)
        return now.state not in _PLACED or now.run != self._place.run

    def _refuse_when_ending(self) -> None:
        """A late command, or the poller of a background process, must not take a place nobody would give back."""
        if self._ending.is_set():
            raise PlacementCancelled("this subagent has ended")

    def _recover(self) -> tuple[FleetRoute, str]:
        """Another machine, from the last snapshot. Returns its route and what the subagent must know."""
        self._refuse_when_ending()  # asking alone would place it anew
        place = self._elsewhere(self._wait_for_place())
        with self._arriving:
            self._refuse_when_ending()
            if self._leaving:
                self._pack_up()
            else:
                self._end_background(None)
            self._place = place
            return self._go_on()

    def _elsewhere(self, place: Any) -> Any:
        """Wait until the placement is on a machine it may stay on. This host cannot take over: the tools are bound to
        another one."""
        while place.state not in _PLACED or place.leave or place.ssh is None:
            self._refuse_when_ending()
            if self._cancelled():
                raise PlacementCancelled("stopped while waiting for another machine")
            time.sleep(_POLL_S)
            place = self._ask_to_move()
        if not self._scheduler.started(self.id):
            raise RuntimeError("the machine was taken back before work began there")
        return place

    def _ask_to_move(self) -> Any:
        place = self._scheduler.move(self.id)
        if place.host is not None and place.run != self._place.run:
            self._leaving = True
        return place

    def _step_aside(self) -> tuple[FleetRoute, str] | None:
        """Before a command: when this machine is wanted for something else, take the work to another one, or wait
        here until there is one or this one is free again."""
        if not self._scheduler.status(self.id).leave:
            return None
        self._elsewhere(self._ask_to_move())
        return self._recover() if self._leaving else None

    def _must_stop(self) -> bool:
        """Asked while a command runs. It gets half of the scheduler's grace to finish, and is only stopped once there
        is another machine: without one it is paused and goes on later."""
        with self._deciding:
            if self._leaving:
                return True
            if not self._scheduler.status(self.id).leave:
                self._wanted_since = None
                return False
            self._wanted_since = self._wanted_since or time.monotonic()
            if time.monotonic() - self._wanted_since < _FINISH_S:
                return False
            place = self._ask_to_move()
            return self._leaving and self._scheduler.started(self.id) and place.run != self._place.run

    def _pack_up(self) -> None:
        """Take the work from the machine it leaves. The placement has moved on already, so the scheduler no longer
        pauses what runs here under the old label, nor looks after it."""
        with self._snapshotting:
            self._end_background(self._run)
            try:
                for job in ask_hub(self._client.jobs, open_only=True):
                    if job["label"] == self._place.run:
                        ask_hub(self._client.cancel, job["id"])
                        ask_hub(self._client.wait, job["id"], 10)
                if self.tree is not None:
                    taken_at = time.time()
                    self._kept, self._kept_at = remote_worktree.snapshot(self.tree, self._run), taken_at
                    remote_worktree.remove(self.tree, self._run)
            except Exception as exc:  # health: allow BLE001 -- the subagent is told how old its files are
                logger.warning("subagent %s: leaving its machine failed: %s", self.id, exc)
        self._leaving, self._wanted_since = False, None

    def _go_on(self) -> tuple[FleetRoute, str]:
        route = self._settle_in()
        bind(self.task_id, route, keep_environment=True)
        if self.tree is None:
            state = "Its files did not survive: this is an empty directory."
        elif self._kept is None:
            state = "No snapshot had been taken: this is the commit you started from."
        else:
            state = f"The files are as they were {int(time.time() - self._kept_at)} s ago; check your latest edits."
        return route, f"[You now work on another machine, in {route.cwd}. {state}]"

    def context_note(self, route: FleetRoute) -> str:
        """What the child is told, on its goal message so the system prompt stays as it was built."""
        if self.tree is None:
            return (f"\n\n[WORKSPACE] Your commands and files are in {route.cwd}, an empty directory on another machine. "
                    "Files you leave there are not kept: put what matters in your answer.")
        return (f"\n\n[WORKSPACE] You work in {route.cwd}, a git worktree on another machine, on your own branch "
                f"{self.tree.branch}. It was made from commit {self.tree.base[:12]}; uncommitted changes in the original "
                "checkout are not in it, and paths of that checkout do not exist here. Commit your work: the branch is "
                "brought back when you finish. There are no logins on this machine, so do not push or use private services. "
                "Each execute_code call starts fresh here.")

    # ── work ──

    def _run(self, script: str, label: str | None = None) -> str:
        """Bash on the machine, for the worktree's own upkeep."""
        job = uuid.uuid4().hex
        ask_hub(self._client.start, self._place.host, ["bash", "-c", script], job=job, timeout=_SCRIPT_TIMEOUT_S,
                label=self._place.run if label is None else label)
        deadline = time.monotonic() + _SCRIPT_TIMEOUT_S + 60
        while not (now := ask_hub(self._client.wait, job, 5))["final"]:
            if time.monotonic() > deadline or (not now["host_connected"] and self._down()):
                self._client.abandon(job)
                raise RuntimeError("the machine stopped responding")
        if now["state"] != "exited" or now["code"] != 0:
            said = ask_hub(self._client.read, job, "err").decode("utf-8", "replace").strip()[-400:]
            forget(self._client, job)
            raise RuntimeError(f"preparing the machine failed: {said or now.get('reason') or now['state']}")
        out = ask_hub(self._client.read, job, "out").decode("utf-8", "replace")
        forget(self._client, job)
        return out

    def _ran(self) -> None:
        """After a command: keep a recent snapshot here, off the subagent's path."""
        if self.tree is None or time.time() - self._kept_at < _SNAPSHOT_EVERY_S or not self._snapshotting.acquire(False):
            return
        self._in_background(self._keep, "fleet-snapshot", self.tree)

    def _keep(self, tree: remote_worktree.RemoteWorktree) -> None:
        try:
            taken_at = time.time()
            self._kept, self._kept_at = remote_worktree.snapshot(tree, self._run), taken_at
        except Exception as exc:  # health: allow BLE001 -- the previous snapshot stands; the next command tries again
            logger.warning("subagent %s: snapshot failed: %s", self.id, exc)
        finally:
            self._snapshotting.release()

    # ── end ──

    def end(self) -> dict | None:
        """Bring the work home and give the place back. Returns what the asking agent is told about its branch."""
        if self._place is None:
            return None
        self._ending.set()
        with self._arriving:
            pass  # a move under way is finished first: only then is it known which machine has the work
        try:
            if self._place.ssh is None:
                return None
            self._end_background(self._run)
            if self.tree is None:
                return None
            with self._snapshotting:  # a snapshot under way reads the tree this is about to remove
                try:
                    return remote_worktree.bring_home(self.tree, self._run)
                except Exception as exc:  # health: allow BLE001 -- whatever failed, the agent hears where the work is
                    logger.warning("subagent %s: bringing its work home failed: %s", self.id, exc)
                    return {"branch": None, "commit": None,
                            "uncommitted": self.tree.snapshot_ref if self._kept else None,
                            "error": f"Its final state could not be fetched ({exc}). It is still on the machine in "
                                     f"{self.tree.path}" + (", and an earlier snapshot is here." if self._kept else ".")}
        finally:
            self._over.set()
            unbind(self.task_id)
            self._scheduler.release(self.id)
