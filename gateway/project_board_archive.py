"""A board task's chat follows its card: archived once when the work is done, restored when it continues.

``project_cards.chat_archived`` is the durable marker of one move to Done. ``NULL``: not handled yet.
``1``: archived here, so new work restores the chat. ``0``: the person had archived it already, so it
stays theirs. A chat they restore from the Archive keeps its marker and is not archived again."""
import asyncio
import json
import logging

from gateway import project_board_sessions as sessions
from gateway.session_authorities import async_owner_scope
from gateway.session_contract import SessionActor, SessionRef
from gateway.session_persistence import authority_persistence
from gateway.session_runtime_workers import track_mutation
from hermes_cli import project_pull_request
from hermes_cli.sqlite_util import write_txn

logger = logging.getLogger(__name__)


def _has_boards(authority):
    return (authority_persistence(authority).scope.profile_dir / 'projects.db').is_file()


def _one(authority, where, *values):
    with sessions.database(authority) as db:
        return db.execute(f'SELECT * FROM project_cards WHERE {where}', values).fetchone()


def _mark(authority, row, value):
    # Bookkeeping only: the card's revision is what a person's action compares.
    with sessions.database(authority) as db, write_txn(db):
        db.execute('UPDATE project_cards SET chat_archived=? WHERE project_id=? AND id=? AND session_id=?',
                   (value, row['project_id'], row['id'], row['session_id']))


def _finished_chat(authority, sid):
    """The chat's record when it may be archived now, else None: it is working, waiting on the person,
    or a chat that never leaves on its own."""
    from gateway.session_home import is_home
    from gateway.session_project_manager import is_project_manager
    store = authority_persistence(authority)
    record = store.sessions.get(sid)
    if (record is None or record.hidden or record.pinned or record.source == 'cron'
            or is_home(store, sid) or is_project_manager(store, sid)):
        return None
    live = authority.sessions.get(sid)
    if (sid in authority.executing or (live is not None and live.controls.waiting_kinds())
            or _work_waits(store.admissions.list(session_id=sid))):
        return None
    return record


def _work_waits(pending):
    """Whether a turn is running or waiting to run. Notices held behind a turn a restart cut off are
    neither: they never run on their own, and the work was called done since."""
    stopped = any(a.status == 'unknown' for a in pending)
    return any(a.status == 'started' or (a.status == 'queued' and not (stopped and sessions._machinery(a)))
               for a in pending)


async def _set_archived(authority, row, archived):
    from gateway.project_board_rpc import BoardCaller
    from gateway.session_active_chats import archived_quietly
    from gateway.session_assist import _sidebar
    sid = row['session_id']
    actor = SessionActor(row['owner'], authority.profile_id,
                         frozenset({'session:read', 'session:create', 'session:control'}), 'project-board')
    await _sidebar(BoardCaller(authority, actor), SessionRef(authority.profile_id, sid), {'archived': archived})
    await archived_quietly(authority, sid, archived)


async def _restore(authority, row):
    if row['chat_archived']:
        record = await asyncio.to_thread(authority_persistence(authority).sessions.get, row['session_id'])
        if record is not None and record.archived:
            await _set_archived(authority, row, False)
    await asyncio.to_thread(_mark, authority, row, None)


def _closed(card, row):
    """Whether the work was called finished: declared by the agent or the person, or its pull request merged.
    A turn that merely ended with nothing to ask is Done on the board, and its chat stays where it is."""
    link = card['pr']
    link = json.loads(link) if isinstance(link, str) else link
    return card['status'] == 'done' and bool(
        row['completed_by'] or (link and project_pull_request.stored_state(link) == 'MERGED'))


def due(card, row):
    """Whether the card moved to or from finished since its chat was last handled."""
    if not row['session_id']:
        return False
    return _closed(card, row) if row['chat_archived'] is None else card['status'] != 'done'


async def follow(authority, pid, cid):
    """Bring the chat in line with its card. The caller holds the card's lock. A refusal (the gateway
    is draining, the chat just changed) leaves the marker, so the next look at the card tries again."""
    try:
        row = await asyncio.to_thread(_one, authority, 'project_id=? AND id=?', pid, cid)
        if row is None or not due(row, row):
            return
        if row['status'] != 'done':
            await _restore(authority, row)
            return
        record = await asyncio.to_thread(_finished_chat, authority, row['session_id'])
        if record is None:
            return
        if not record.archived:
            await _set_archived(authority, row, True)
        await asyncio.to_thread(_mark, authority, row, int(not record.archived))
    except Exception:  # health: allow BLE001 -- the card's own action or read already succeeded
        logger.debug('Archiving the chat of card %s deferred', cid, exc_info=True)


async def reopen(authority, sid):
    """The person wrote in the chat: it is live work again before its turn even starts."""
    try:
        if not await asyncio.to_thread(_has_boards, authority):
            return
        row = await asyncio.to_thread(_one, authority, 'session_id=? AND chat_archived IS NOT NULL', sid)
        if row is not None:
            await _restore(authority, row)
    except Exception:  # health: allow BLE001 -- the message is admitted; the card's next refresh restores it
        logger.debug('Restoring chat %s deferred', sid, exc_info=True)


def settling(authority, row):
    """Whether the card's lock is held by ``_settle``, which is brief, rather than by a person's action."""
    return (row['project_id'], row['id']) in getattr(authority, '_board_settling', ())


async def _settle(authority, where, *values):
    from gateway import project_board_rpc as rpc
    try:
        async with async_owner_scope(authority):
            found = await asyncio.to_thread(_one, authority, where, *values)
            if found is None:
                return
            key = found['project_id'], found['id']
            async with rpc._lock(authority, key):
                held = authority.__dict__.setdefault('_board_settling', set())
                held.add(key)
                try:
                    row = await asyncio.to_thread(_one, authority, 'project_id=? AND id=?', *key)
                    if row is None:
                        return
                    if row['dismissed_at'] is None:
                        config = await asyncio.to_thread(rpc._read, authority, rpc.board.settings, row['project_id'])
                        await rpc._refresh(authority, row, config)
                    else:
                        await follow(authority, *key)  # off the board: its status is final until new work
                finally:
                    held.discard(key)
    except Exception:  # health: allow BLE001 -- the board's next read settles the card
        logger.debug('Settling a board card deferred', exc_info=True)


def turn_ended(authority, sid):
    """The chat's queue ran dry: settle its card without waiting for someone to open the board."""
    if _has_boards(authority):
        track_mutation(authority, _settle(authority, 'session_id=?', sid))


async def _clear_backlog(authority, rows):
    for row in rows:
        if authority.retiring or getattr(authority, 'retired', False):
            return
        await _settle(authority, 'project_id=? AND id=?', row['project_id'], row['id'])


def _backlog(authority):
    if not _has_boards(authority):
        return []
    with sessions.database(authority) as db:
        return db.execute("""SELECT project_id, id FROM project_cards
                             WHERE status='done' AND chat_archived IS NULL AND session_id IS NOT NULL""").fetchall()


async def recover(authority):
    """Work that was done before its chat could be archived, at an earlier version or a restart."""
    if rows := await asyncio.to_thread(_backlog, authority):
        authority._board_archive_backlog = asyncio.create_task(
            _clear_backlog(authority, rows), name='project-board-archive')
