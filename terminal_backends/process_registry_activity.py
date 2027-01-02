"""Progress sampling for jobs already owned by the terminal process registry."""

from dataclasses import dataclass, field, replace
from pathlib import Path
import threading
import time
from typing import TYPE_CHECKING

from agent.activity_ledger import ActivityEvent, ActivityKind, ActivityLedger
from agent.turn_liveness import activity_bound
from agent.completion_notices.rendering import HEARTBEAT_OUTPUT_CHARS
from gateway.status import get_process_start_time
from hermes_constants import get_hermes_home
from hermes_cli.process_identity import _pid_alive_matches, _process_create_time
from terminal_backends.hosted_scope import sandbox_visible
from terminal_backends.process_registry_results import raw_output_tail


@dataclass
class ProcessActivity:
    home: Path
    window: float
    writer: ActivityLedger
    pid: int | None = None
    birth: float | None = None
    last_progress: float = field(default_factory=time.monotonic)
    last_progress_at: float = field(default_factory=time.time)
    last_output_at: float | None = None
    counters: dict[tuple[int, float], tuple[float, int | None, int | None]] = field(default_factory=dict)
    evidence: ActivityEvent | None = None
    sampled_at: float = 0


def _io_moved(io) -> int | None:
    """Bytes this process moved through any descriptor. Linux ``read_chars``/``write_chars`` count
    sockets and pipes, so an ``ssh`` waiting on remote work shows its keepalives here while its
    CPU, local output and disk writes all stay at zero. Other platforms fall back to their byte counts."""
    for names in (("read_chars", "write_chars"), ("read_bytes", "write_bytes")):
        counts = [getattr(io, name, None) for name in names]
        if all(isinstance(count, int) for count in counts):
            return sum(int(count) for count in counts if count is not None)
    return None


def _counters(session) -> dict[tuple[int, float], tuple[float, int | None, int | None]]:
    if session.pid_scope != "host" or session.wsl_chain or not session.pid:
        return {}
    # psutil is optional on older Python installs supported by embedded Hermes.
    try:
        import psutil  # health: allow PLC0415 -- optional host-only process counters
    except ImportError:
        return {}

    try:
        root = psutil.Process(session.pid)
        birth = root.create_time()
        if session.host_start_time is not None and get_process_start_time(session.pid) != session.host_start_time:
            return {}
        result = {}
        for process in (root, *root.children(recursive=True)):
            with process.oneshot():
                try:
                    created = birth if process is root else process.create_time()
                    cpu = process.cpu_times()
                except psutil.Error:
                    continue
                try:
                    io = process.io_counters()
                    written, moved = io.write_bytes, _io_moved(io)
                except (AttributeError, NotImplementedError, psutil.Error):
                    written = moved = None
                result[process.pid, created] = (cpu.user + cpu.system, written, moved)
        return result if root.is_running() else {}
    except (OSError, psutil.Error):
        return {}


def _on_timer(counters) -> bool:
    """Is any process asleep on a timer (``sleep 1200``, ``time.sleep``)? A job waiting for a set
    time is doing what it was told, so it must not wake its agent as stalled. Linux only."""
    for pid, _ in counters:
        try:
            if "nanosleep" in Path(f"/proc/{pid}/wchan").read_text(encoding="utf-8"):
                return True
        except OSError:
            continue
    return False


def track_process_activity(session) -> None:
    sid = session.parent_session_id or session.session_key
    if not sid:
        return
    home = Path(session.activity_home) if session.activity_home else get_hermes_home()
    session.activity_home = str(home)
    pid = session.pid if session.pid_scope == "host" and not session.wsl_chain else None
    session.activity = ProcessActivity(home, activity_bound("process_stall_s", 300),
                                       ActivityLedger(sid, home), pid, _process_create_time(pid) if pid else None)
    session.activity.writer.append(ActivityEvent(
        ActivityKind.PROCESS, session.id, time.time(), session.id, "started",
        pid=pid, birth=session.activity.birth, notifying=session.notify_on_complete,
    ))


def finish_process_activity(session) -> None:
    if activity := session.activity:
        activity.writer.append(ActivityEvent(ActivityKind.PROCESS, session.id, time.time(), session.id, "finished"))


def rebind_process_activity(session, session_id: str) -> None:
    """A subagent's handoff moves evidence and future notices to its parent."""
    if not session_id or session.parent_session_id == session_id:
        return
    with session._lock:
        if session.exited:
            return
        session.parent_session_id = session_id
        if activity := session.activity:
            finish_process_activity(session)
            activity.writer = ActivityLedger(session_id, activity.home)
            receipt = activity.evidence or ActivityEvent(
                ActivityKind.PROCESS, session.id, time.time(), session.id, "handed off",
                pid=activity.pid, birth=activity.birth, notifying=session.notify_on_complete,
            )
            activity.writer.append(receipt)


def sample_process_activity(session, now: float, mono: float) -> str | None:
    activity = session.activity
    if activity is None or session.exited:
        return None
    counters = _counters(session)
    with session._lock:
        if session.exited:
            return None
        return _update_sample(session, activity, counters, now, mono)


def _update_sample(session, activity, counters, now, mono) -> str | None:
    shared = counters.keys() & activity.counters.keys()
    cpu = sum(max(0, counters[key][0] - activity.counters[key][0]) for key in shared) if shared else None
    written = sum(value for _, value, _ in counters.values() if value is not None)
    # Remote work (``ssh host 'job > log'``) burns no local CPU and prints nothing; bytes on its socket
    # are the only local sign it is alive, so they count as progress like CPU and output do.
    moved = any(counters[key][2] is not None and activity.counters[key][2] is not None
                and counters[key][2] > activity.counters[key][2] for key in shared)
    output_changed = activity.last_output_at != session.last_output_at
    activity.counters = counters
    activity.last_output_at = session.last_output_at
    if not shared:
        activity.last_progress = mono  # restart the CPU observation window after an unsupported sample
    if output_changed or cpu or moved or (counters.keys() - shared) or _on_timer(counters):
        activity.last_progress, activity.last_progress_at = mono, now

    stalled = bool(activity.window and cpu == 0 and not output_changed and not moved
                   and mono - activity.last_progress >= activity.window)
    previous = activity.evidence
    new_stall = stalled and not (previous and previous.stalled)
    if new_stall:
        activity.last_progress_at = now
    detail = ("No output or CPU progress. Inspect, kill, or restart this job as appropriate." if stalled
              else "Running" if counters else "Running · CPU counters unavailable")
    activity.evidence = ActivityEvent(
        ActivityKind.PROCESS, session.id, activity.last_progress_at, session.id, detail,
        last_output_at=activity.last_output_at, cpu_seconds_delta=cpu,
        bytes_written=written if any(value is not None for _, value, _ in counters.values()) else None,
        stalled=stalled, pid=activity.pid, birth=activity.birth, notifying=session.notify_on_complete,
    )
    recovered = previous and previous.stalled and not stalled
    notify_changed = previous is not None and previous.notifying != activity.evidence.notifying
    if new_stall or recovered or notify_changed or (mono - activity.sampled_at >= 30 and
                                   (previous is None or previous.at != activity.evidence.at)):
        activity.writer.append(activity.evidence)
        activity.sampled_at = mono
    if new_stall:
        return f"Background process {session.id} stalled for {activity.window:g}s. {detail}"
    return None


def session_process_activity(registry, session_ids: tuple[str, ...], session_key: str = "") -> tuple[list[ActivityEvent], tuple[str, ...]]:
    home = str(get_hermes_home())
    keys = {*session_ids, session_key} - {""}
    with registry._lock:
        sessions = [session for session in registry._running.values()
                    if not session.exited and sandbox_visible(session.sandbox_key)
                    and session.activity_home == home
                    and (session.parent_session_id in session_ids or
                         (not session.parent_session_id and session.session_key in keys))]
    evidence, notifying = [], []
    for session in sessions:
        session = registry._refresh_detached_session(session)
        registry._reconcile_local_exit(session)
        if session is None or session.exited:
            continue
        sample = session.activity.evidence if session.activity else None
        if sample is None:
            sample = ActivityEvent(ActivityKind.PROCESS, session.id, session.started_at, session.id, "Running")
        evidence.append(replace(sample, last_output_at=session.last_output_at))
        if session.notify_on_complete and not sample.stalled:
            notifying.append(session.id)
    return evidence, tuple(notifying)


def worker_process_activity(events, known_ids: set[str]) -> list[ActivityEvent]:
    """Reconcile an activity receipt from a different interpreter against its recorded PID."""
    latest = {event.ref: event for event in events if event.kind is ActivityKind.PROCESS}
    return [event for ref, event in latest.items() if ref not in known_ids and event.pid is not None
            and event.birth is not None and _pid_alive_matches(event.pid, event.birth) is True]


if TYPE_CHECKING:
    from terminal_backends.process_registry import ProcessSession


class ProcessActivityMixin:
    # ── heartbeat ───────────────────────────────────────────────────────────
    def arm_heartbeat(self, session: "ProcessSession", seconds: int) -> int:
        """Enable periodic heartbeat events for ``session``; returns the effective interval."""
        from terminal_backends.process_registry import HEARTBEAT_MIN_SECONDS  # health: allow PLC0415 -- public registry default

        seconds = max(int(seconds), HEARTBEAT_MIN_SECONDS)
        session.heartbeat_seconds = seconds
        session._heartbeat_last = time.time()
        # The output baseline stays at spawn (field default 0), never here: the spawn call
        # arms the heartbeat only after its bookkeeping, and a fast-starting process has
        # already written its first lines by then. Those lines belong to the first heartbeat.
        self._ensure_heartbeat_thread()
        return seconds

    def _ensure_heartbeat_thread(self) -> None:
        with self._lock:
            if self._heartbeat_thread is not None and self._heartbeat_thread.is_alive():
                return
            self._heartbeat_thread = threading.Thread(
                target=self._heartbeat_loop, name="process-heartbeat", daemon=True)
            self._heartbeat_thread.start()

    def _heartbeat_loop(self) -> None:
        """One daemon thread for every heartbeat session: reader threads block on the pipe and
        cannot keep time, and a per-process timer would leak one thread per job."""
        from terminal_backends import process_registry as implementation  # health: allow PLC0415 -- registry imports this mixin

        while True:
            time.sleep(implementation.HEARTBEAT_TICK_SECONDS)
            now = time.time()
            with self._lock:
                sampled = [s for s in self._running.values() if s.activity is not None and not s.exited]
                due = [s for s in self._running.values()
                       if s.heartbeat_seconds > 0 and not s.exited
                       and now - s._heartbeat_last >= s.heartbeat_seconds]
            mono = time.monotonic()
            for session in sampled:
                self._sample_liveness(session, now, mono)
            for session in due:
                self._emit_heartbeat(session, now)

    def _sample_liveness(self, session: "ProcessSession", now: float, mono: float) -> None:
        if message := sample_process_activity(session, now, mono):
            event = {**self._watch_event_base(session), "type": "process_stalled", "message": message}
            event.pop("command", None)  # the diagnostic only needs the registry handle
            self.completion_queue.put(event)

    def _emit_heartbeat(self, session: "ProcessSession", now: float) -> None:
        """Queue a heartbeat carrying the output since the last one. A tick with nothing new is
        skipped outright: every queued event costs the owner a full model turn, and "still running,
        no output" is already visible on the process surfaces (status stack, /agents dock)."""
        session._heartbeat_last = now
        with session._lock:
            delta = session.total_output_chars - session._heartbeat_total_at_last
            new = min(delta, len(session.output_buffer))
            output = raw_output_tail(session, min(new, HEARTBEAT_OUTPUT_CHARS)) if new > 0 else ""
            session._heartbeat_total_at_last = session.total_output_chars
        if not output:
            return
        omitted = new - len(output)
        session._heartbeat_seq += 1
        notification = {
            **self._watch_event_base(session),
            "type": "heartbeat",
            "seq": session._heartbeat_seq,
            "interval": session.heartbeat_seconds,
            "elapsed": int(now - session.started_at) if session.started_at else 0,
            "output": output,
            "omitted": omitted,
            "started_at": session.started_at,
        }
        self._redact_liveness_event(notification)
        self.completion_queue.put(notification)
