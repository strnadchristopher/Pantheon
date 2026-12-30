"""The shared Active list: the chats the person has open, one list for every client of a profile.

Stored in the profile's ``state.db`` (``state_meta`` key ``active_chats.v1``), so it survives a gateway
restart and reads the same from every device. A client opening a chat adds it
(``session.active_chats.add``), an admitted prompt from an attached client adds its chat, and closing
removes it everywhere (``session.active_chats.remove``). Every change is pushed at once to every
client of the profile as ``active_chats.changed`` carrying the whole list, so no client has to poll.

``closed`` beside the list names the chats a person closed and nobody opened since, so a client, also one
that was away, closes its own view of them. A chat that left Active because it was archived or deleted,
or because the list was full, is not in it: someone may still be reading that one.

Closing an empty chat nobody used (no messages, nothing admitted, no turn) deletes it instead of
leaving it in history. Closing a chat whose turn is running only takes it off the list: the turn
finishes and the chat stays in history (``turn: "continues"`` in the reply).
"""
from __future__ import annotations

import asyncio
import json
import logging
import time
from functools import partial

from persistence.core.errors import AuthorityRefusal

from gateway.session_persistence import authority_persistence
from gateway.session_runtime_workers import tracked_write
from gateway.shared_reads import list_thread, shared_reads
from tui_gateway.transport import send_to_all

logger = logging.getLogger(__name__)

KEY = 'active_chats.v1'
#: The list keeps the newest this many: an Active list longer than this is history.
LIMIT = 48
#: Closes remembered for clients that were away; a chat closed longer ago than this many closes is forgotten.
CLOSED_LIMIT = 48


def _load(store):
    raw = store.state_meta.get(KEY)
    try:
        held = json.loads(raw) if raw else {}
    except ValueError:
        held = {}
    items = [item for item in held.get('items', ()) if isinstance(item, dict) and isinstance(item.get('id'), str)]
    closed = [item for item in held.get('closed', ()) if isinstance(item, dict) and isinstance(item.get('id'), str)]
    return raw, int(held.get('revision') or 0), items, closed


def _store_items(store, change):
    """Apply *change* (``items, closed -> (items, closed) | None``) with compare-and-swap; returns (changed, revision)."""
    for _ in range(8):
        raw, revision, items, closed = _load(store)
        updated = change(items, closed)
        if updated is None:
            return False, revision
        items, closed = updated
        value = json.dumps({'revision': revision + 1, 'items': items[:LIMIT], 'closed': closed[:CLOSED_LIMIT]},
                           separators=(',', ':'))
        if raw is None:
            if store.state_meta.get(KEY) is None:
                store.state_meta.set(KEY, value)
                return True, revision + 1
            continue
        if store.state_meta.replace(KEY, raw, value):
            return True, revision + 1
    raise AuthorityRefusal('session_busy', detail='the Active list kept changing; try again')


def _logical(store, session_id):
    """The id a chat is listed under: its lineage root, so a compression does not drop it."""
    try:
        return store.lineage.conversation_root(session_id) or session_id
    except Exception:  # health: allow BLE001 -- a store without lineage roots lists the id as given
        return session_id


def eligible(store, session_id):
    """Only a person's own visible chat belongs in Active (no manager, no job chat, no hidden Bot Chat, no cron run)."""
    from gateway.session_listing import _LOCAL_SOURCES
    from gateway.session_job_chat import is_job_chat
    from gateway.session_project_manager import is_project_manager
    row = store.sessions.get(session_id)
    if row is None or row.archived or row.hidden or row.source not in _LOCAL_SOURCES or row.source == 'cron':
        return False
    return not is_project_manager(store, session_id) and not is_job_chat(store, session_id)


def _add(store, session_id, now):
    listed = eligible(store, session_id)
    logical = _logical(store, session_id)

    def change(items, closed):
        # Open again, also when it cannot be listed (read from the Archive): no longer closed.
        still_closed = [item for item in closed if item['id'] != logical]
        if len(still_closed) == len(closed) and (not listed or (items and items[0]['id'] == logical)):
            return None
        if listed:
            items = [{'id': logical, 'at': now}, *(item for item in items if item['id'] != logical)]
        return items, still_closed
    return _store_items(store, change)


def _remove(store, session_id, *, by_person=False):
    logical = _logical(store, session_id)
    tip = store.lineage.tip(session_id) or session_id

    def change(items, closed):
        kept = [item for item in items if item['id'] not in (logical, session_id)]
        if len(kept) == len(items):
            return None
        if by_person:
            closed = [{'id': logical, 'tip': tip}, *(item for item in closed if item['id'] != logical)]
        return kept, closed
    return _store_items(store, change)


async def add(authority, session_id):
    """Put *session_id* first in Active; pushes the new list when it changed. Returns whether it did."""
    store = authority_persistence(authority)
    changed, _ = await tracked_write(authority, partial(_add, store, session_id, time.time()))
    if changed:
        await publish(authority)
    return changed


async def add_quietly(authority, session_id):
    """``add`` after an admission: Active is a view, so a failure here never fails the send."""
    try:
        await add(authority, session_id)
    except Exception:  # health: allow BLE001 -- the admission already succeeded
        logger.debug('active chats: add failed for %s', session_id, exc_info=True)


async def drop_quietly(authority, session_id):
    """A deleted or archived chat leaves Active on every client at once."""
    try:
        store = authority_persistence(authority)
        changed, _ = await tracked_write(authority, partial(_remove, store, session_id))
        if changed:
            await publish(authority)
    except Exception:  # health: allow BLE001 -- the delete already succeeded; rows() drops it anyway
        logger.debug('active chats: drop failed for %s', session_id, exc_info=True)


async def archived_quietly(authority, session_id, archived):
    """The gateway itself archived or restored a chat: push the list even when it did not change, so
    every client reads its chats again."""
    try:
        if archived:
            await tracked_write(authority, partial(_remove, authority_persistence(authority), session_id))
        await publish(authority)
    except Exception:  # health: allow BLE001 -- the archive already succeeded; rows() drops it anyway
        logger.debug('active chats: archive push failed for %s', session_id, exc_info=True)


def rows(authority):
    """The Active list as ``session.list`` picker rows, newest first; gone or archived chats drop out."""
    store = authority_persistence(authority)
    _, revision, items, closed = _load(store)
    out = []
    for item in items:
        sid = item['id']
        tip = store.lineage.tip(sid) or sid
        row = store.sessions.get(tip)
        if row is None or row.archived or not eligible(store, sid):
            continue
        running = tip in authority.executing
        out.append({'id': sid, 'session_id': tip, 'resolved_id': tip, 'title': row.title or '',
                    'source': row.source, 'started_at': row.started_at, 'message_count': row.message_count,
                    'model': row.model, 'archived': False, 'running': running, 'active_since': item.get('at')})
    if out:
        from gateway.session_picker_fields import live_picker_page
        from gateway.session_assist import decorate_rows
        out = live_picker_page(authority, out, len(out), picker=True)
        out = decorate_rows(authority, out)
        from gateway.session_latest import attach_latest
        attach_latest(authority, out)
    # Every id a client may hold the closed chat under.
    gone = dict.fromkeys(sid for item in closed for sid in (item['id'], item.get('tip')) if sid)
    return {'revision': revision, 'sessions': out, 'closed': list(gone)}


def _profile_name(store):
    from gateway.session_listing import _own_profile
    try:
        return _own_profile(store)
    except Exception:  # health: allow BLE001 -- the event still names the profile by id
        return None


async def publish(authority):
    """Push the whole list to every client of this profile (each socket once). Changes that land while one push is
    being built share the next one: it carries them all."""
    await shared_reads(authority).read('active_chats', partial(_publish, authority))


async def _publish(authority):
    store = authority_persistence(authority)
    listing = await list_thread(rows, authority)
    payload = {**listing, 'profile_id': str(authority.profile_id), 'profile': _profile_name(store)}
    frame = {"jsonrpc": "2.0", "method": "event", "params": {"type": "active_chats.changed", "session_id": "",
                                                             "payload": payload}}
    send_to_all(list(authority.events.values()), frame, logger, wait=False)  # on the loop: never wait for a reader


def _never_used(store, authority, session_id):
    row = store.sessions.get(session_id)
    if row is None or row.message_count:
        return False
    if session_id in authority.executing:
        return False
    try:
        if store.admissions.list(session_id=session_id):
            return False
    except Exception:  # health: allow BLE001 -- unknown admissions: keep the chat
        return False
    return True


async def remove(connection, session_id):
    """Close *session_id* everywhere. Returns ``{removed, deleted, turn}``."""
    authority = connection.authority
    store = authority_persistence(authority)
    tip = await asyncio.to_thread(lambda: store.lineage.tip(session_id) or session_id)
    changed, _ = await tracked_write(authority, partial(_remove, store, session_id, by_person=True))
    deleted = False
    if await asyncio.to_thread(_never_used, store, authority, tip):
        row = await asyncio.to_thread(store.sessions.get, tip)
        from gateway.session_contract import SessionRef
        from gateway.session_mutations import mutate_session
        try:
            result = await mutate_session(authority, connection.actor, SessionRef(authority.profile_id, tip), {
                'session_id': tip, 'request_id': f'active-close:{tip}', 'expected_revision': row.runtime_revision,
                'expected_generation': row.runtime_generation, 'operation': 'delete', 'payload': {}})
            deleted = tip in (result.get('deleted_ids') or ())
        except AuthorityRefusal:
            logger.debug('active chats: empty chat %s was not deleted', tip, exc_info=True)
    running = tip in authority.executing
    if changed or deleted:
        await publish(authority)
    return {'removed': changed, 'deleted': deleted, 'turn': 'continues' if running else 'none'}


def _session_id(params):
    sid = params.get('session_id')
    if set(params) - {'session_id', 'profile'} or not isinstance(sid, str) or not sid or len(sid) > 256:
        raise AuthorityRefusal('invalid_params', field='session_id')
    return sid


async def list_rpc(connection, ref, params):
    if set(params) - {'profile'}:
        raise AuthorityRefusal('invalid_params')
    if 'session:read' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    return await list_thread(rows, connection.authority)


async def add_rpc(connection, ref, params):
    sid = _session_id(params)
    # The rule session.read and session.archive apply: this profile's socket acts on its own chats.
    if 'session:control' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    store = authority_persistence(connection.authority)
    if await asyncio.to_thread(store.sessions.get, sid) is None:
        raise AuthorityRefusal('not_found', field='session_id')
    added = await add(connection.authority, sid)
    listing = await asyncio.to_thread(rows, connection.authority)
    return {'added': added, **listing}


async def remove_rpc(connection, ref, params):
    sid = _session_id(params)
    if 'session:control' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    outcome = await remove(connection, sid)
    listing = await asyncio.to_thread(rows, connection.authority)
    return {**outcome, **listing}


def handlers(connection):
    return {'session.active_chats': partial(list_rpc, connection),
            'session.active_chats.add': partial(add_rpc, connection),
            'session.active_chats.remove': partial(remove_rpc, connection)}
