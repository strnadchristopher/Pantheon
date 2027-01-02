"""Read evidence from the existing session-owned wake mechanisms."""

from __future__ import annotations

from agent.activity_ledger import ActivityEvent, ActivityLedger, project_activity
from agent.agent_init_session import agent_interface
from agent.subagents.background import live_delegations_by_parent
from cron.jobs import is_job_runnable, is_terminal_job, snapshot_jobs
from hermes_cli.goals import load_goal
from hermes_cli.heartbeat import HeartbeatManager
from terminal_backends.hosted_scope import hosted_scope


def session_lineage(session_id: str, persistence=None, *, agent=None) -> tuple[str, ...]:
    store = persistence if persistence is not None else agent_interface(agent) if agent is not None else None
    return (store.lineage.lineage(session_id) if store is not None else ()) or (session_id,)


def live_background(
    session_ids: tuple[str, ...], *, session_key: str = "", agent=None, jobs=None, delegations=None,
    events: list[ActivityEvent] | None = None,
):
    from terminal_backends.process_registry import process_registry
    from terminal_backends.process_registry_activity import session_process_activity, worker_process_activity

    processes, notifying = session_process_activity(process_registry, session_ids, session_key)
    waiting = list(notifying)
    if hosted_scope() is not None:
        return processes, tuple(waiting)

    worker_processes = worker_process_activity(events or [], {item.ref for item in processes})
    processes.extend(worker_processes)
    waiting.extend(item.name for item in worker_processes if item.notifying and not item.stalled)
    delegations = live_delegations_by_parent() if delegations is None else delegations
    waiting.extend(f"subagent {unit}" for sid in session_ids for unit in delegations.get(sid, ()))
    sid = session_ids[-1]
    if (goal := load_goal(sid)) is not None and goal.status == "active":
        waiting.append("/goal")
    if HeartbeatManager(sid).is_active():
        waiting.append("/heartbeat")
    for job in (snapshot_jobs() if jobs is None else jobs):
        if (job.get("creator_session_id") in session_ids and job.get("next_run_at")
                and is_job_runnable(job) and not is_terminal_job(job)):
            waiting.append(job.get("name") or "a scheduled job")
    review = getattr(agent, "_background_review_run", None)
    if review is not None and not review.cancel_requested.is_set() and not review.request_done.is_set():
        waiting.append("background review")
    return processes, tuple(waiting)


def session_activity(session_id: str, *, session_key: str = "", agent=None, persistence=None,
                     jobs=None, delegations=None) -> dict:
    session_ids = session_lineage(session_id, persistence, agent=agent)
    events = [event for sid in session_ids for event in ActivityLedger(sid).recent()]
    events.sort(key=lambda event: event.at)
    processes, waiting = live_background(session_ids, session_key=session_key, agent=agent,
                                         jobs=jobs, delegations=delegations, events=events)
    row = persistence.sessions.get(session_ids[-1]) if persistence is not None else None
    last_activity = getattr(agent, "_last_activity_ts", None)
    observed_at = last_activity if isinstance(last_activity, (float, int)) else getattr(row, "last_activity_at", None)
    return project_activity(events, processes=processes, waiting=waiting, observed_at=observed_at)
