"""Profile-local activity evidence shared by gateway owners and managed workers."""

from __future__ import annotations

import hashlib
import json
import logging
import os
import time
import uuid
from collections import OrderedDict
from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import asdict, dataclass, replace
from enum import Enum
from pathlib import Path
from threading import Lock
from typing import Any

from agent.periodic_scheduler import schedule
from agent.turn_liveness import activity_bound
from hermes_constants import get_hermes_home
from terminal_backends.hosted_scope import current_sandbox_key

logger = logging.getLogger(__name__)
_READ_BYTES = 128 * 1024
_VISIBLE_EVENTS = 30
# Parsed tails by path, with the file identity they were read at. A sidebar poll reads every recent
# chat's ledger, and nearly all of them are unchanged since the last poll.
_PARSED_LEDGERS = 128
_parsed: OrderedDict[Path, tuple[tuple[int, int, int], tuple[ActivityEvent, ...]]] = OrderedDict()
_parsed_lock = Lock()


class ActivityState(str, Enum):
    WORKING = "working"
    WAITING = "waiting_on_background"
    IDLE = "idle"
    STALLED = "stalled"


class ActivityKind(str, Enum):
    MODEL_STARTED = "model_started"
    MODEL_FINISHED = "model_finished"
    TOOL_STARTED = "tool_started"
    TOOL_FINISHED = "tool_finished"
    CALL_STALLED = "call_stalled"
    FALSE_CONTINUATION = "false_continuation"
    PROCESS = "process"
    WORKSPACE = "workspace"


@dataclass(frozen=True)
class ActivityEvent:
    kind: ActivityKind
    name: str
    at: float
    ref: str = ""
    detail: str = ""
    last_output_at: float | None = None
    cpu_seconds_delta: float | None = None
    bytes_written: int | None = None
    files_changed: tuple[str, ...] = ()
    commits: tuple[str, ...] = ()
    pid: int | None = None
    birth: float | None = None
    stalled: bool = False
    turn_id: str = ""
    notifying: bool = False


class ActivityLedger:
    def __init__(self, session_id: str, home: Path | None = None):
        digest = hashlib.sha256(f"{current_sandbox_key()}\0{session_id}".encode()).hexdigest()
        self.path = (home or get_hermes_home()) / "session-activity" / f"{digest}.jsonl"

    def append(self, event: ActivityEvent) -> None:
        try:
            self.path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            payload = ("\n" + json.dumps(asdict(event), separators=(",", ":")) + "\n").encode()
            # One append write so concurrent tool workers cannot interleave records.
            descriptor = os.open(self.path, os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_BINARY", 0), 0o600)
            with os.fdopen(descriptor, "wb", buffering=0) as stream:
                stream.write(payload)
        except OSError:
            logger.warning("Unable to append session activity evidence", exc_info=True)

    def recent(self) -> list[ActivityEvent]:
        events = []
        try:
            with self.path.open("rb") as stream:
                # Taken before the read: an append landing in between is read again next time.
                stat = os.fstat(stream.fileno())
                version = (stat.st_ino, stat.st_size, stat.st_mtime_ns)
                with _parsed_lock:
                    held = _parsed.get(self.path)
                    if held is not None and held[0] == version:
                        _parsed.move_to_end(self.path)
                        return list(held[1])
                offset = max(0, stream.seek(0, os.SEEK_END) - _READ_BYTES)
                stream.seek(offset)
                if offset:
                    stream.readline(_READ_BYTES)
                for line in stream.read(_READ_BYTES).splitlines():
                    try:
                        data = json.loads(line)
                        data["kind"] = ActivityKind(data["kind"])
                        for field in ("files_changed", "commits"):
                            if field in data:
                                data[field] = tuple(data[field])
                        events.append(ActivityEvent(**data))
                    except (KeyError, ValueError, TypeError):
                        continue
            with _parsed_lock:
                _parsed[self.path] = (version, tuple(events))
                _parsed.move_to_end(self.path)
                while len(_parsed) > _PARSED_LEDGERS:
                    _parsed.popitem(last=False)
        except FileNotFoundError:
            pass
        except OSError:
            logger.warning("Unable to read session activity evidence", exc_info=True)
        return events


def _owner_alive(event: ActivityEvent) -> bool:
    if event.pid is None:
        return True
    from hermes_cli.process_identity import _pid_alive_matches

    return _pid_alive_matches(event.pid, event.birth) is not False


def project_activity(
    events: list[ActivityEvent], *, processes: list[ActivityEvent] | tuple[ActivityEvent, ...] = (),
    waiting: tuple[str, ...] = (), observed_at: float | None = None, now: float | None = None,
) -> dict[str, Any]:
    """Project the four states from unfinished calls and current background evidence."""
    calls: dict[str, ActivityEvent] = {}
    faults: dict[str, ActivityEvent] = {}
    last_model = last_tool = failure = None
    current_turn = ""
    for event in events:
        if event.kind is ActivityKind.MODEL_STARTED:
            if event.turn_id != current_turn:
                calls.clear()
                faults.clear()
                current_turn = event.turn_id
            last_model = calls[event.ref] = event
            failure = None
        elif event.kind is ActivityKind.TOOL_STARTED:
            last_tool = calls[event.ref] = event
        elif event.kind in (ActivityKind.MODEL_FINISHED, ActivityKind.TOOL_FINISHED):
            calls.pop(event.ref, None)
            faults.pop(event.ref, None)
        elif event.kind is ActivityKind.CALL_STALLED and event.ref in calls:
            faults[event.ref] = event
        elif event.kind is ActivityKind.FALSE_CONTINUATION:
            failure = event

    working = [call for call in calls.values() if _owner_alive(call)]
    abandoned = [replace(call, detail="The call owner exited before reporting completion.", stalled=True)
                 for call in calls.values() if call not in working]
    stalled = [*abandoned, *faults.values(), *(item for item in processes if item.stalled)]
    if stalled:
        state, evidence = ActivityState.STALLED, max(stalled, key=lambda item: item.at)
    elif working:
        state, evidence = ActivityState.WORKING, working[-1]
    elif waiting:
        state, evidence = ActivityState.WAITING, ActivityEvent(ActivityKind.PROCESS, waiting[0], 0)
    elif failure:
        state, evidence = ActivityState.STALLED, failure
    else:
        state, evidence = ActivityState.IDLE, None
    stamps = [item.at for item in (*events, *processes)]
    at = max(stamps + ([observed_at] if observed_at is not None else []), default=None)
    return {
        "state": state.value,
        "name": evidence.name if evidence else "",
        "reason": evidence.detail if evidence else "",
        "last_activity_at": at,
        "seconds_since_activity": round(max(0, (time.time() if now is None else now) - at), 1)
        if at is not None else None,
        "last_model_call": asdict(last_model) if last_model else None,
        "last_tool_call": asdict(last_tool) if last_tool else None,
        "background": [asdict(item) for item in processes],
        "waiting": list(waiting),
        "events": [asdict(item) for item in events[-_VISIBLE_EVENTS:]],
    }


def _call_bound(kind: ActivityKind, expected: float | None) -> float:
    if kind is ActivityKind.MODEL_STARTED:
        return activity_bound("model_bound_s", min(expected or 600, 600))
    return activity_bound("tool_bound_s", expected or 900)


def _nudge_overdue_call(agent, kind: ActivityKind, message: str, turn: str) -> None:
    if not turn or str(getattr(agent, "_current_turn_id", "") or "") != turn:
        return
    nudge = f"[System liveness check] {message}"
    if kind is ActivityKind.TOOL_STARTED and getattr(agent, "api_mode", "") != "codex_app_server":
        agent.steer(nudge)
    elif getattr(agent, "_liveness_redirected_turn", None) != turn:
        # A redirect can unwind one overdue request in the current turn. A provider that
        # never answers must still be subject to its own hard timeout and abort policy.
        agent._liveness_redirected_turn = turn
        agent.redirect(nudge)


@contextmanager
def observe_call(
    agent: Any, kind: ActivityKind, name: str, expected: float | None = None, *, watchdog: bool = True,
) -> Iterator[None]:
    session_id = getattr(agent, "session_id", "")
    if not isinstance(session_id, str) or not session_id:
        yield
        return
    from hermes_cli.process_identity import _process_create_time

    ledger = ActivityLedger(session_id)
    ref = uuid.uuid4().hex
    turn = str(getattr(agent, "_current_turn_id", "") or "")
    ledger.append(ActivityEvent(kind, name, time.time(), ref, pid=os.getpid(), birth=_process_create_time(),
                                turn_id=turn))
    bound = _call_bound(kind, expected) if watchdog else 0.0

    lock = Lock()
    active = True

    def overdue() -> bool:
        label = "Model call" if kind is ActivityKind.MODEL_STARTED else "Tool"
        message = (f"{label} {name} exceeded its expected {bound:g}s bound. "
                   "Inspect what is still running before cancelling or retrying.")
        with lock:
            if not active:
                return False
            ledger.append(ActivityEvent(ActivityKind.CALL_STALLED, name, time.time(), ref, message, stalled=True))
        agent._emit_diagnostic_status(message)
        _nudge_overdue_call(agent, kind, message, turn)
        return False

    timer = schedule(overdue, bound) if bound else None
    try:
        yield
    finally:
        with lock:
            active = False
        if timer:
            timer.cancel()
        finished = ActivityKind.MODEL_FINISHED if kind is ActivityKind.MODEL_STARTED else ActivityKind.TOOL_FINISHED
        ledger.append(ActivityEvent(finished, name, time.time(), ref))


def observe_tool_call(agent, name: str, arguments: dict, expected: float | None):
    """Use the executor's budget, including any registered or argument-declared floor."""
    from agent.tool_dispatch_helpers import _NEVER_PARALLEL_TOOLS, _extend_tool_timeout
    from agent.tool_executor_deadline import deadline_with_floor, declared_deadline_floor

    # Inline interactive tools own their wait, including an unlimited human response window.
    if name in _NEVER_PARALLEL_TOOLS:
        return observe_call(agent, ActivityKind.TOOL_STARTED, name, watchdog=False)
    bound = _extend_tool_timeout(name, deadline_with_floor(expected, declared_deadline_floor(name, arguments)))
    return observe_call(agent, ActivityKind.TOOL_STARTED, name, bound)


def format_activity(snapshot: dict, *, show_age: bool = True) -> str:
    state = snapshot["state"]
    if state == ActivityState.WAITING:
        label = f'Waiting on {snapshot["name"]}'
    else:
        label = state.capitalize()
    age = snapshot["seconds_since_activity"]
    return f"{label} · last activity {int(age)}s ago" if show_age and age is not None else label
