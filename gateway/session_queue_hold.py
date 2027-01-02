"""A person's Stop holds the queued input behind the turn it stopped.

Desktop's Stop pauses the queue (website/docs/user-guide/desktop.md): the queued messages stay listed,
and none runs until the person resumes the queue, sends new input, or edits/deletes the rows. The
queue is this owner's FIFO, so the hold is too; a client that only paused its own panel showed
"paused" while the owner ran the next message.

The hold names request ids, not admission ids: an edit (``prompt.replace_queued``) admits its
replacement under the client's new submission id, which inherits the hold before it is admitted, so
the drain never claims it in between (ids are never pruned while held: an edit's id is reserved
before its row exists). Input admitted after the Stop (a background-process wake) is not held, but
waits behind the held rows in FIFO order.

The hold and the claim are one decision on the owner loop: the drain checks the head before its
preflight, and the claim's loop-side stamp checks it again, returning a row a Stop held while that
claim was in flight to the queue unstarted (``SessionAuthority._claim_next``). The release is one
decision too: new input lifts the hold in its admission's commit step, only when that write created
the row (a duplicate's receipt never does), and a drain exits on a hold only if the hold still names
the head in the step it exits in, so a Resume that lands mid-claim is never lost.

Only a person's own input waits for them. What Pantheon queued itself (a background job's wake, another
agent's message) is never resumed by anyone, so a held one sat in the thread for good: when its turn
comes it is written into the chat's history without a model call (``gateway.session_completion_notes``),
and the next turn reads it there. A summary for a coordinator's chat still runs.

The hold is durable: each change mirrors the session's held ids into ``state_meta`` (off the loop,
latest state wins), and the next owner adopts them before its first drain (``load_boot_holds``,
``adopt``), so a restart, forced or not, never runs input a person paused.
"""
import asyncio
import json
import logging
import threading
from dataclasses import asdict

logger = logging.getLogger(__name__)

HOLD_PREFIX = 'gateway.queue_hold.v1.'
_write_lock = threading.Lock()


def _write_hold(store, live, session_id):
    """Store the hold as it is when this write runs: any order of queued writes ends on the latest set."""
    with _write_lock:
        try:
            store.state_meta.set(HOLD_PREFIX + session_id, json.dumps(sorted(live.held_requests)))
        except Exception:
            logger.warning('Could not persist the queue hold for %s', session_id, exc_info=True)


def _persist(authority, session_id):
    live = authority.sessions.get(session_id)
    if live is None:
        return
    from gateway.session_authority import authority_persistence
    store = authority_persistence(authority)
    try:
        loop = asyncio.get_running_loop()
    except RuntimeError:
        _write_hold(store, live, session_id)
        return
    loop.run_in_executor(None, _write_hold, store, live, session_id)


def load_boot_holds(persistence):
    """``{session_id: request ids}`` the previous owner held; read once at boot, before any drain."""
    holds = {}
    for entry in persistence.state_meta.list_prefix(HOLD_PREFIX):
        try:
            ids = {str(value) for value in json.loads(entry.value or '[]')}
        except (TypeError, ValueError):
            continue
        if ids:
            holds[entry.key[len(HOLD_PREFIX):]] = ids
    return holds


def adopt(authority, session_id, live):
    """Fold the hold a previous owner persisted into ``live`` (once, the first time this owner reads it)."""
    boot = getattr(authority, 'boot_holds', None)
    if boot and session_id in boot:
        live.held_requests |= boot.pop(session_id)


def adopted(authority, session_id):
    """The session's live state with any persisted hold folded in."""
    live = authority.sessions[session_id]
    adopt(authority, session_id, live)
    return live


def automatic(payload):
    """Whether Pantheon or another agent queued this input, not a person."""
    return 'local_automation_v1' in payload or 'agent_message_v1' in payload


def holds_head(live, pending, first):
    """Whether the drain must leave ``first`` (the FIFO head) queued."""
    return first is not None and first['request_id'] in live.held_requests and not automatic(first['payload'])


def queue_held(live, pending):
    """The pending snapshot's ``queue_held``: a queued row in it is held."""
    return any(row['status'] == 'queued' and row['input_id'] in live.held_requests for row in pending)


def hold(authority, ref, generation):
    """Hold every row queued now (the Stop's caller already stopped *generation*, in this same loop
    step). A row a claim committed after that generation is held too: its stamp has not run yet (it
    runs on this loop), and returns it to the queue. False when nothing was queued: an empty hold
    would only gate unrelated input admitted later."""
    live = authority.sessions[ref.session_id]
    queued = {row['request_id'] for row in authority._pending_rows(ref)
              if row['status'] == 'queued' or (row['status'] == 'started' and (row['generation'] or 0) > generation)}
    if not queued:
        return False
    live.held_requests |= queued
    _persist(authority, ref.session_id)
    authority._publish_pending(ref)
    return True


def inherit(authority, ref, old_request_id, new_request_id):
    """An edit of a held row stays held under its replacement's request id."""
    live = authority.sessions.get(ref.session_id)
    if live is not None and old_request_id in live.held_requests:
        live.held_requests.add(new_request_id)
        _persist(authority, ref.session_id)


def lift(authority, session_id):
    """Clear the hold; the caller publishes and schedules (``release``, or the admission of a
    person's new input, whose own publish and drain scheduling follow in the same step)."""
    live = authority.sessions.get(session_id)
    if live is None:
        return
    adopt(authority, session_id, live)
    had = bool(live.held_requests)
    live.held_requests.clear()
    if had:
        _persist(authority, session_id)


def release(authority, ref):
    """Lift the hold and let the FIFO run. A no-op (no publish) when nothing was held. A drain still
    running (one returning a claim the hold caught) re-checks the hold before it exits, so the
    ``rescan`` this schedule leaves it claims the head (``SessionAuthority._claim_with_retry``)."""
    live = authority.sessions.get(ref.session_id)
    if live is None:
        return False
    adopt(authority, ref.session_id, live)
    if not live.held_requests:
        return False
    lift(authority, ref.session_id)
    authority._publish_pending(ref)
    authority._schedule(ref)
    return True


async def resume_queue(connection, ref, params):
    """``prompt.resume_queue``: the person resumes the queue their Stop held."""
    connection.authority.authorize(connection.actor, ref, 'session:control')
    release(connection.authority, ref)
    return asdict(connection.authority._handle(ref))
