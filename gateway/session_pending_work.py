"""Whether an idle session still has work out that will start its next turn.

The board projection stores the answer in each card's status, so Oracle's attention list, the project
boards and every client read one rule. It reads in-memory owner state only: no model, no transcript."""
import time

from gateway.restart_when_idle import delegation_units, queued_notice_units
from gateway.session_persistence import authority_persistence


def _process_owners(runner):
    """The sessions a live notify watcher will wake. A job flagged as stalled counts: its exit still
    wakes the session, and a job that only waits on another one looks stalled the whole time."""
    from terminal_backends.process_registry import process_registry
    for process_id in list(getattr(runner, '_live_process_watchers', ()) or ()):
        process = process_registry.get(process_id)
        if (process is not None and process.notify_on_complete
                and not process_registry.is_completion_consumed(process_id)):
            yield process.parent_session_id or process.session_key


def will_wake(authority, sid):
    """A background process with completion notification, a background subagent, a finished subagent's
    notice still being delivered, or a compute job whose result has not reached the chat (``compute_watch``)."""
    runner = authority.runner
    owners = set(_process_owners(runner))
    owners.update(unit['session'] for unit in delegation_units(time.time()) + queued_notice_units(runner))
    owners.update(getattr(authority, 'compute_owners', ()))
    owners.discard(None)
    if not owners:
        return False
    live = authority.sessions.get(sid)
    lineage = authority_persistence(authority).lineage.lineage(sid)
    return not owners.isdisjoint({sid, *lineage, *((live.route,) if live else ())})
