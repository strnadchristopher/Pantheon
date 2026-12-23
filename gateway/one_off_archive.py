"""Simple one-off chats leave the list on their own, minutes after they are answered.

Follows the ``sessions.auto_archive`` setting, whose idle sweep still covers everything else. A short chat
outside projects and boards that has been read and quiet for ``_QUIET_SECONDS`` is judged once by a small
model (``agent/one_off.py``). The archive is the sweep's own: its transaction re-checks pins, queued work
and activity, and writing in the chat brings it back. ``_KEY`` remembers the activity each chat was judged
at, so one that was kept, or that the person restored, is left alone until something new happens in it."""
import asyncio
import json
import logging
import time

from agent import one_off
from gateway import project_board_sessions as board_sessions
from gateway.session_active_chats import archived_quietly
from gateway.session_authorities import async_owner_scope
from gateway.session_persistence import authority_persistence
from gateway.session_runtime_workers import tracked_write
from gateway.session_waiting import missed

logger = logging.getLogger(__name__)
_KEY = 'one_off_archive.v1'
_TICK_SECONDS = 60
_QUIET_SECONDS = 10 * 60
_RETRY_SECONDS = 10 * 60
# More messages than this (tool results included) is not a simple one-off.
_MAX_MESSAGES = 80
_REQUEST_CHARS = 300
_REPLY_CHARS = 1200  # of the start and of the end: an open question usually comes last


def _enabled():
    from gateway.run import _load_gateway_config
    from session_retention import read_auto_archive_enabled
    return read_auto_archive_enabled(_load_gateway_config())


def _carded(authority, store):
    if not (store.scope.profile_dir / 'projects.db').is_file():
        return set()
    with board_sessions.database(authority) as db:
        return {row['session_id'] for row in
                db.execute('SELECT session_id FROM project_cards WHERE session_id IS NOT NULL')}


def _answered(store, sid):
    """The last turn, when the gateway ran it, completed."""
    latest = store.admissions.latest_admission(session_id=sid, payload_marker='text')
    return latest is None or (latest.status == 'terminal' and latest.outcome == 'completed'
                              and not board_sessions._settled(store, latest).get('failed'))


def _excerpt(text):
    text = text.strip()
    return text if len(text) <= 2 * _REPLY_CHARS else f'{text[:_REPLY_CHARS]}\n[...]\n{text[-_REPLY_CHARS:]}'


def _due(authority, now):
    """``([chat to judge], {session id: activity})``, latest first, at most one call's worth."""
    from gateway.session_home import is_home
    from gateway.session_project_manager import is_project_manager
    from persistence.conversation.sessions import SessionOrder, SessionQuery, SessionWindow
    store = authority_persistence(authority)
    judged = json.loads(store.state_meta.get(_KEY) or '{}')
    carded = _carded(authority, store)
    rows = store.sessions.list_sessions(
        SessionQuery(exclude_sources=('cron',), order=SessionOrder.LAST_ACTIVE, require_user_message=True),
        SessionWindow(limit=200), compact_rows=True)
    chats, seen = [], {}
    for entry in rows:
        row, at = entry.session, entry.last_active
        sid = row.session_id
        if (not at or at > now - _QUIET_SECONDS or judged.get(sid) == at or entry.unread or row.pinned or row.archived
                or row.project_id or (row.message_count or 0) > _MAX_MESSAGES
                or carded & {sid, entry.lineage_root_id, *entry.lineage_ids}
                or is_home(store, sid) or is_project_manager(store, sid)):
            continue
        live = authority.sessions.get(sid)
        if (sid in authority.executing or (live is not None and live.controls.waiting_kinds())
                or missed(authority, sid) or not _answered(store, sid)):
            continue
        reply = store.messages.latest_dialogue_message(sid)
        if not reply or store.messages.latest_conversation_role(sid) != 'assistant':
            continue
        seen[sid] = at
        chats.append({'id': sid, 'title': (row.title or '')[:120], 'request': entry.preview[:_REQUEST_CHARS],
                      'reply': _excerpt(reply)})
        if len(chats) == one_off.MAX_CHATS:
            break
    return chats, seen


def _apply(store, seen, verdicts, cutoff):
    """Archive the finished ones and remember every verdict; returns the archived ids."""
    archived = [sid for sid, done in verdicts.items()
                if done and store.maintenance.auto_archive_lineage(sid, cutoff=cutoff, exclude_pinned=True)]
    judged = json.loads(store.state_meta.get(_KEY) or '{}')
    judged.update({sid: seen[sid] for sid in verdicts})
    kept = sorted(judged.items(), key=lambda item: item[1], reverse=True)[:1000]
    store.state_meta.set(_KEY, json.dumps(dict(kept)))
    return archived


async def sweep(authority):
    """Judge the chats that went quiet and archive the finished one-offs."""
    now = time.time()
    if not await asyncio.to_thread(_enabled):
        return
    chats, seen = await asyncio.to_thread(_due, authority, now)
    if not chats:
        return
    # Short ids: the model copies them back, and a session id says nothing to it.
    ids = {f'c{index}': chat['id'] for index, chat in enumerate(chats, 1)}
    judged = await asyncio.to_thread(one_off.judge, [{**chat, 'id': short} for short, chat in zip(ids, chats)])
    verdicts = {sid: judged.get(short, False) for short, sid in ids.items()}
    store = authority_persistence(authority)
    archived = await tracked_write(authority, lambda: _apply(store, seen, verdicts, now - _QUIET_SECONDS))
    for sid in archived:
        await archived_quietly(authority, sid, True)
    if archived:
        logger.info('Archived %d finished one-off chat(s)', len(archived))


async def _watch(authority):
    delay = _TICK_SECONDS
    while True:
        await asyncio.sleep(delay)
        if authority.retiring or getattr(authority, 'retired', False):
            return
        delay = _TICK_SECONDS
        try:
            async with async_owner_scope(authority):
                await sweep(authority)
        except Exception:  # health: allow BLE001 -- tidying is best effort; the chats stay listed
            logger.warning('Archiving one-off chats failed', exc_info=True)
            delay = _RETRY_SECONDS


def start(authority):
    authority._one_off_archive = asyncio.create_task(_watch(authority), name='one-off-archive')


async def reopen(connection, ref):
    """The person wrote in a chat that was archived on its own: list it again. One they archived stays."""
    from gateway.session_assist import _sidebar
    try:
        store = authority_persistence(connection.authority)
        record = await asyncio.to_thread(store.sessions.get, ref.session_id)
        if record is not None and record.archived and record.auto_archived:
            await _sidebar(connection, ref, {'archived': False})
            await archived_quietly(connection.authority, ref.session_id, False)
    except Exception:  # health: allow BLE001 -- the message is admitted; it can still be restored by hand
        logger.debug('Restoring chat %s failed', ref.session_id, exc_info=True)
