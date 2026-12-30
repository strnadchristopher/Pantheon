"""Usage holds: a chat stopped by a spent subscription (``docs/usage-hold-contract.md``).

The rest of the gateway calls these; the state machine is ``state``, the work is ``switch``.
"""
from __future__ import annotations

import asyncio
import logging
import threading

from gateway.usage_hold import route as routes
from gateway.usage_hold.state import REQUEST_PREFIX, UsageHolds, clock as _now, continued, is_open, view

logger = logging.getLogger(__name__)

POLL_SECONDS = 30.0
_create_lock = threading.Lock()
# Turns nobody is there to answer: they never open a hold.
_UNATTENDED_SOURCES = frozenset({'cron', 'subagent', 'delegate', 'kanban', 'automation', 'webhook', 'batch'})


def service(authority) -> UsageHolds:
    """The owner's holds, loaded from its store on first use (blocking)."""
    holds = getattr(authority, 'usage_holds', None)
    if holds is None:
        with _create_lock:
            holds = getattr(authority, 'usage_holds', None)
            if holds is None:
                holds = authority.usage_holds = UsageHolds(authority)
    return holds


def holding(authority, session_id) -> bool:
    holds = getattr(authority, 'usage_holds', None)
    return holds is not None and holds.holding(session_id)


def blocks(authority, session_id, head) -> bool:
    """Whether the drain must leave ``head`` queued (no I/O)."""
    holds = getattr(authority, 'usage_holds', None)
    return holds is not None and holds.blocks(session_id, head)


def message_arrived(authority, session_id):
    """A person's new message was committed. Blocking."""
    _ending(authority, session_id, 'new_message')


def model_picked(authority, session_id):
    """A person picked a model by hand. Blocking."""
    _ending(authority, session_id, 'model_change')


def chat_reset(authority, session_id):
    _ending(authority, session_id, 'dismiss')


def _ending(authority, session_id, by):
    try:
        service(authority).supersede(session_id, by)
    except Exception:  # health: allow BLE001 -- the person's own action must not fail on the hold
        logger.warning('Could not end the usage hold of %s', session_id, exc_info=True)


# -- settlement ------------------------------------------------------------------------------------

def _attended(authority, live, row, session_id) -> bool:
    from gateway.config import Platform
    from gateway.session_persistence import authority_persistence
    from gateway.session_unattended_unknown import is_unattended
    payload = row.get('payload') or {}
    if live.source is None or live.source.platform != Platform.LOCAL:
        return False
    if is_unattended(row) or payload.get('unattended') or payload.get('finite'):
        return False
    session = authority_persistence(authority).sessions.get(session_id)
    return session is not None and session.source not in _UNATTENDED_SOURCES


def after_settlement(authority, live, ref, row, settled, response, captured) -> dict | None:
    """Run by the settlement worker after the outcome is stored and before it is published.

    Returns ``{'spent': route, 'hold': hold or None}`` for a failure that names a subscription, so the
    completion frame can leave the spent one out of its alternatives and carry ``usage_hold_id``."""
    try:
        from gateway.session_settlement_recovery import completion_payload
        from gateway.session_subscriptions import SWITCHABLE_KINDS
        complete = completion_payload(row, settled, response, captured)
        surface = complete.get('error_surface')
        if complete['status'] == 'error' and str(row.get('request_id') or '').startswith(REQUEST_PREFIX):
            service(authority).followed(ref.session_id)  # its continuation failed; a new hold may follow
        if complete['status'] != 'error' or not isinstance(surface, dict) or surface.get('kind') not in SWITCHABLE_KINDS:
            return None
        with routes.owner_scope(authority):
            found = routes.session_route(authority, ref.session_id, surface)
            if found is None:
                return None
            route, model = found
            config = routes.profile_config()
            stop, resets_at = routes.usage_stop(surface, routes.reading(config, route), _now())
            if not stop or not _attended(authority, live, row, ref.session_id):
                return {'spent': route, 'hold': None}
            hold = service(authority).open(ref.session_id, row, route=route, model=model, resets_at=resets_at,
                                           config=config)
        return {'spent': route, 'hold': hold}
    except Exception:  # health: allow BLE001 -- the turn's outcome publishes with or without a hold
        logger.warning('Could not open a usage hold for %s', ref.session_id, exc_info=True)
        return None


# -- the owner's one watcher -----------------------------------------------------------------------

def start_drive(holds, session_id):
    """Run the hold's outstanding work once; a second call while it runs does nothing."""
    from gateway.usage_hold.switch import drive
    task = holds.tasks.get(session_id)
    if task is None or task.done():
        task = holds.tasks[session_id] = asyncio.create_task(drive(holds, session_id), name='usage-hold-drive')
    return task


async def tick(holds) -> float:
    """One pass over every chat with a hold; returns the seconds until the next is due."""
    delay = POLL_SECONDS
    for session_id in list(holds.records):
        hold = holds.latest(session_id)
        if hold is None or not holds.holding(session_id):
            continue
        try:
            if await asyncio.to_thread(holds.store.sessions.get, session_id) is None:
                holds.records.pop(session_id, None)  # the chat was deleted
                continue
            if is_open(hold) and hold['state'] != 'switching' and not await asyncio.to_thread(
                    holds.reset_due, session_id):
                resets_at = holds.latest(session_id)['resets_at']
                if resets_at and resets_at > _now():
                    delay = min(delay, resets_at - _now())
                continue
            start_drive(holds, session_id)
        except Exception:  # health: allow BLE001 -- one chat's failure must not stop the others
            logger.warning('Usage hold check for %s failed', session_id, exc_info=True)
    return max(delay, 0.05)


async def _watch(holds):
    authority = holds.authority
    while not authority.retiring and not getattr(authority, 'retired', False):
        holds.wake.clear()
        try:
            delay = await tick(holds)
        except asyncio.CancelledError:
            raise
        except Exception:  # health: allow BLE001 -- the watcher outlives any one pass
            logger.warning('Usage hold watcher pass failed', exc_info=True)
            delay = POLL_SECONDS
        try:
            await asyncio.wait_for(holds.wake.wait(), delay)
        except TimeoutError:
            continue
        await asyncio.sleep(1.0)  # a burst of changes is one pass


def recover(holds):
    """At boot: close a hold whose continuation was admitted just before the owner stopped, and settle an
    older client's claimed retry, which either admitted its message (continued) or did not."""
    for session_id in list(holds.records):
        hold = holds.latest(session_id)
        if not is_open(hold):
            continue
        private = hold['private']
        if private.get('driver') != 'client':
            if holds.store.admissions.find(principal_id=private['principal_id'], session_id=session_id,
                                           request_id=REQUEST_PREFIX + hold['hold_id']) is not None:
                holds.edit_open(session_id, hold['hold_id'], continued)
            continue
        admitted = holds.store.admissions.find(principal_id=private['principal_id'], session_id=session_id,
                                               request_id=private['client_request_id'])
        if admitted is None:
            holds.reoffer(session_id, hold['hold_id'], 'The retry did not start.')
        else:
            from gateway.usage_hold.rpc import finish_retry
            finish_retry(holds, session_id, hold['hold_id'])


async def start(authority):
    """Load the owner's holds before any FIFO runs; ``watch`` re-arms them."""
    holds = await asyncio.to_thread(service, authority)
    await asyncio.to_thread(recover, holds)


def watch(authority):
    """One watcher per owner, on its loop."""
    holds = authority.usage_holds
    if holds.watch is None or holds.watch.done():
        holds.loop, holds.wake = asyncio.get_running_loop(), asyncio.Event()
        holds.watch = asyncio.create_task(_watch(holds), name='usage-hold-watch')


__all__ = ['REQUEST_PREFIX', 'after_settlement', 'blocks', 'chat_reset', 'holding', 'message_arrived',
           'model_picked', 'service', 'start', 'start_drive', 'tick', 'view', 'watch']
