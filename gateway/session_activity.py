"""Authorized liveness reads for the session authority."""

import asyncio

from agent.activity_ledger import ActivityLedger
from agent.session_liveness import session_activity
from agent.subagents.background import live_delegations_by_parent
from cron.jobs import snapshot_jobs
from gateway.session_persistence import authority_persistence
from persistence.core.errors import AuthorityRefusal


async def activity(connection, ref, params):
    if set(params) - {"session_id", "profile"} or not isinstance(ref.session_id, str) or not ref.session_id:
        raise AuthorityRefusal("invalid_params")
    await connection.authority.resolve(connection.actor, ref)
    owner = connection.authority
    return await asyncio.to_thread(session_activity, ref.session_id, agent=owner.agent(ref),
                                   persistence=authority_persistence(owner))


def activity_summaries(rows, persistence):
    """Read sidebar evidence off the gateway event loop."""
    jobs = snapshot_jobs()
    delegates = live_delegations_by_parent()
    for row in rows:
        sid = row["session_key"]
        if row["current"] or row["status"] != "idle" or ActivityLedger(sid).path.exists() or sid in delegates:
            evidence = session_activity(sid, persistence=persistence, jobs=jobs, delegations=delegates)
            row["activity"] = {key: evidence[key] for key in ("state", "name", "last_activity_at", "reason")}
    return rows
