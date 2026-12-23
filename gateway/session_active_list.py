"""``session.active_list`` on the session authority: the live state of the turns it owns.

Desktop's silent-turn check (``session-states.ts`` ``onEventSilence``) and its sidebar poll read
this verb. Unregistered here, the WS fell back to the legacy sidecar's handler, which lists only
the sidecar's own ``_sessions`` and never an authority-owned session: a foreground tool quiet for
45 s read as a reaped turn, and Desktop painted "Hermes ended this turn without a reply" over a
turn that was still running. Rows keep ``server._session_live_item``'s shape; ``id`` and
``session_key`` are both the session id, as ``session.resume`` reports them.
"""
from __future__ import annotations

import asyncio

from gateway.session_activity import activity_summaries
from gateway.session_persistence import authority_persistence
from persistence.core.errors import AuthorityRefusal


def _status(live, handle, pending) -> str:
    if handle.execution_state == 'running':
        from gateway.session_server_requests import open_requests
        sid = handle.ref.session_id
        # A question holds the turn: a shared control (approval) or a viewer request (clarify batch,
        # sudo, secret, vault) still open on the stream.
        asked = live.controls.snapshot(sid, handle.execution_generation) or open_requests(live.event_stream, sid)
        return 'waiting' if asked else 'working'
    # Admitted, not yet claimed by the drain: the turn exists, its agent has not started.
    return 'starting' if any(row['status'] == 'queued' for row in pending) else 'idle'


def _with_waiting(authority, sessions):
    from gateway.session_waiting import attach
    return [attach(authority, row, row['id']) for row in sessions]


async def active_list(connection, ref, params):
    has_inm = 'if_none_match' in params
    if_none_match = params.get('if_none_match')
    if (set(params) - {'profile', 'current_session_id', 'if_none_match'}
            or (if_none_match is not None and not isinstance(if_none_match, str))):
        raise AuthorityRefusal('invalid_params')
    if 'session:read' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    from gateway.session_live_listing import live_entries
    from persistence.conversation.sessions import INTERNAL_LISTING_SOURCES
    from gateway.session_project_manager import listed_as_chat, manager_ids
    current = str(params.get('current_session_id') or '')
    managers = await asyncio.to_thread(manager_ids, authority_persistence(connection.authority))
    rows = []
    for entry in await live_entries(connection.authority, connection.actor):
        row = entry.row
        # The same population as the live ``session.list`` feed, hidden chats included: a hidden
        # chat open in a pane still needs its turn's liveness. A Project Manager is not a chat (G1):
        # its pane reads its own turn, and a client listing these rows would show it as one.
        if (row.get('source') in INTERNAL_LISTING_SOURCES or entry.closed
                or not listed_as_chat(managers, entry.session_id, row.get('chat_id'))):
            continue
        sid, started = entry.session_id, float(row.get('started_at') or 0)
        rows.append({'current': sid == current, 'id': sid, 'session_key': sid,
                     'last_active': float(row.get('ended_at') or started), 'started_at': started,
                     'message_count': int(row.get('message_count') or 0),
                     'model': str(row.get('model') or ''), 'preview': '', 'title': row.get('title') or '',
                     'source': row.get('source'), 'status': _status(entry.live, entry.handle, entry.pending)})
    sessions = await asyncio.to_thread(activity_summaries, rows, authority_persistence(connection.authority))
    from gateway.session_latest import attach_latest
    sessions = await asyncio.to_thread(attach_latest, connection.authority, sessions)
    sessions = await asyncio.to_thread(_with_waiting, connection.authority, sessions)
    for row in sessions:  # ``preview`` was always empty here: the same one line as ``latest`` (G3)
        row['preview'] = row.get('latest') or ""
    if has_inm:
        from gateway.session_controls import _wire_etag
        etag = _wire_etag(sessions)
        if if_none_match and if_none_match == etag:
            return {'sessions': [], 'etag': etag, 'not_modified': True}
        return {'sessions': sessions, 'etag': etag}
    return {'sessions': sessions}
