"""Canonical native Projects RPCs. Triage admits work to the chat's existing owner FIFO."""
import asyncio
from functools import partial
from dataclasses import dataclass
import json
import logging
import time
from typing import cast
import uuid
from weakref import WeakValueDictionary

from pydantic import ValidationError

from agent import title_generator
from gateway import (project_board_archive, project_board_files as files, project_board_inspections,
                     project_board_sessions as sessions)
from gateway.owner_identity import same_owner
from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authorities import async_owner_scope, require_serving
from gateway.session_contract import SessionActor, SessionRef, Submission
from gateway.session_persistence import authority_persistence
from gateway.session_project_manager import is_project_manager, resolve_rpc
from gateway.session_runtime_workers import track_mutation
from gateway.session_waiting import clear as clear_missed
from hermes_cli import project_board as board, project_pull_request, projects_db
from hermes_cli.sqlite_util import write_txn
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.project_board import (BoardActParams, BoardAttachParams, BoardDeleteParams, BoardDetachParams,
                                                 BoardProjectParams, BoardSaveParams, BoardSettingsParams)
from tui_gateway.contracts.registry import CANONICAL_METHODS

logger = logging.getLogger(__name__)
_SETTLE_WAIT = 2
_SETTLED_TTL = 20  # seconds a finished card is reused before its chat is read in full again
_ACTION_STATES = {
    'triage': {'todo'}, 'shelve': {'triage', 'running', 'needs_you', 'done', 'pr_open'},
    'retry': {'needs_you'}, 'reopen': {'done'}, 'merge': {'pr_open'}, 'dismiss': {'done'},
    'complete': {'needs_you', 'running'},
}


@dataclass(frozen=True)
class BoardCaller:
    """An owner-loop caller without a viewer or a native transport grant."""
    authority: object
    actor: SessionActor
    native_owner = False
    transport = None

    async def interrupt(self, ref, params):
        from gateway.session_busy_controls import interrupt_session
        return await interrupt_session(self.authority, self.actor, ref, params)


def handlers(connection):
    from gateway.session_home_attention import handlers as attention
    from gateway.session_home_overview import overview_rpc
    methods = {f'projects.board.{name}': partial(_handle, connection, name)
               for name in ('list', 'save', 'attach', 'detach', 'act', 'delete', 'settings', 'configure')}
    return {**methods, 'projects.manager.resolve': partial(resolve_rpc, connection),
            'home.overview': partial(overview_rpc, connection), **attention(connection)}


def _own(actor, row):
    return 'session:operator' in actor.capabilities or same_owner(row['owner'], actor.subject)


def _lock(authority, key):
    if not hasattr(authority, '_board_locks'):
        authority._board_locks = WeakValueDictionary()
    return authority._board_locks.setdefault(key, asyncio.Lock())


def _read(authority, operation, *args):
    with sessions.database(authority) as db:
        return operation(db, *args)


def _change(db, row, changes):
    with write_txn(db):
        return board.update(db, row, **changes)


def _require_project_session(authority, session_id):
    from gateway.session_home import is_home
    store = authority_persistence(authority)
    if is_home(store, session_id):
        raise AuthorityRefusal('invalid_project', field='session_id',
                               detail='Shared Home does not belong to a project.')
    if is_project_manager(store, session_id):
        raise AuthorityRefusal('invalid_project', field='session_id',
                               detail='A Project Manager cannot be a board card.')


def _link_session(authority, row, session_id):
    with sessions.database(authority) as db, write_txn(db):
        _require_project_session(authority, session_id)
        return board.update(db, row, session_id=session_id)


async def _handle(connection, name, ref, params):
    actor, authority = connection.actor, connection.authority
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if not _PURPOSE_CAPABILITIES['interactive'] <= actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    try:
        model = cast(type[BoardProjectParams | BoardSettingsParams], CANONICAL_METHODS[f'projects.board.{name}'].params)
        request = model.model_validate(params, strict=True)
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    pid = request.project_id if 'project_id' in request.model_fields_set else None
    if pid is not None and not pid.strip():
        raise AuthorityRefusal('invalid_params', field='project_id')
    if name == 'settings':
        return await asyncio.to_thread(_read, authority, board.settings, pid)
    if name == 'configure':
        changes = request.model_dump(exclude_unset=True, exclude={'project_id', 'profile'})
        return await asyncio.to_thread(_read, authority, board.configure, pid, changes)
    if name == 'list':
        return {'cards': await _list(connection, pid)}
    if isinstance(request, BoardSaveParams):
        revision = request.revision if 'revision' in request.model_fields_set else None
        async with _lock(authority, (pid, request.id)):
            card = await asyncio.to_thread(_read, authority, board.save, actor, pid, request.id, revision, request.body)
        if card['status'] == 'todo' and card['title'] == board.title(card['body']) and board.needs_title(card['body']):
            _title_later(authority, card)
        return {'card': await asyncio.to_thread(sessions.named_card, authority, card)}
    if isinstance(request, BoardAttachParams):
        async with _lock(authority, (pid, request.id)):
            card = await asyncio.to_thread(files.attach, authority, actor, pid, request.id, request.name,
                                           request.content_base64)
        return {'card': await asyncio.to_thread(sessions.named_card, authority, card)}
    if isinstance(request, BoardDetachParams):
        async with _lock(authority, (pid, request.id)):
            card = await asyncio.to_thread(files.detach, authority, actor, pid, request.id, request.attachment_id)
        return {'card': await asyncio.to_thread(sessions.named_card, authority, card)}
    if isinstance(request, BoardDeleteParams):
        async with _lock(authority, (pid, request.id)):
            deleted = await asyncio.to_thread(_read, authority, board.delete, actor, pid, request.id)
            if deleted is not None:
                await asyncio.to_thread(files.discard, board.attachments(deleted), authority)
        return {'deleted': deleted is not None}
    request = cast(BoardActParams, request)
    if request.action == 'merge':
        # A disconnected caller cannot release the card lock while its GitHub write is in flight.
        return await asyncio.shield(track_mutation(authority, _locked_act(connection, request)))
    return await _locked_act(connection, request)


def _title_later(authority, card):
    """Name a To Do in the background; the board's next poll shows it."""
    if not hasattr(authority, '_board_title_tasks'):
        authority._board_title_tasks = set()
    task = asyncio.create_task(_title_todo(authority, card))
    authority._board_title_tasks.add(task)
    task.add_done_callback(authority._board_title_tasks.discard)


async def _title_todo(authority, card):
    pid, cid, body = card['project_id'], card['id'], card['body']
    try:
        project = await asyncio.to_thread(_read, authority, board.project_name, pid)
        async with async_owner_scope(authority):
            name = await asyncio.to_thread(title_generator.generate_title, body, project=project)
        if name and name.strip():
            await asyncio.to_thread(_read, authority, board.name_todo, pid, cid, body, name.strip())
    except Exception:
        logger.debug('Project card title generation failed', exc_info=True)


async def _locked_act(connection, request):
    async with _lock(connection.authority, (request.project_id, request.id)):
        card = await _act(connection, request)
        await project_board_archive.follow(connection.authority, request.project_id, request.id)
        return {'card': await asyncio.to_thread(sessions.named_card, connection.authority, card)}


def _rows(db, pid, actor):
    config = board.settings(db, pid)
    # Dismissed Done cards leave the board; their chats stay in the Archive.
    return config, [r for r in db.execute('SELECT * FROM project_cards WHERE project_id=? AND dismissed_at IS NULL '
                                          'ORDER BY rowid', (pid,))
                    if _own(actor, r)]


async def _list(connection, pid):
    authority = connection.authority
    config, rows = await asyncio.to_thread(_read, authority, _rows, pid, connection.actor)
    allowed = []
    for row in rows:
        if row['session_id'] and 'session:operator' not in connection.actor.capabilities:
            try:
                authority.authorize(connection.actor, SessionRef(authority.profile_id, row['session_id']), 'session:read')
            except AuthorityRefusal as exc:
                if exc.reason == 'permission_denied':
                    continue
                if exc.reason != 'not_found':
                    raise
        allowed.append(row)
    return await listed_cards(authority, allowed, config)


def _chat_mark(authority, row):
    """What changes whenever a finished card's chat does: its runtime counters and its title."""
    store = authority_persistence(authority).sessions
    return store.runtime_counters(row['session_id']), store.get_title(row['session_id'])


def _settled(authority, rows, config):
    """The cards already read as finished whose row, board and chat are as they were then."""
    held, now, found = authority.__dict__.setdefault('_board_settled', {}), time.monotonic(), {}
    if not held:
        return found
    busy = authority_persistence(authority).admissions.pending_targets(
        statuses=frozenset({'queued', 'started', 'unknown'}))
    for row in rows:
        entry = held.get((row['project_id'], row['id']))
        if (entry is not None and now < entry[0] and row['session_id'] not in busy and entry[1] == (tuple(row), config)
                and entry[2] == _chat_mark(authority, row)):
            found[row['id']] = dict(entry[3])
    return found


async def listed_cards(authority, rows, config):
    """Each row's card, named, as it stands now. Most of a board is finished work: reading all of it again
    on every look, each second, kept a core busy for cards that had not moved."""
    settled = await asyncio.to_thread(_settled, authority, rows, config)
    cards = []
    for row in rows:
        card = settled.get(row['id'])
        if card is None:
            finished = row['status'] == 'done' and row['session_id'] and (
                not row['pr'] or project_pull_request.stored_state(json.loads(row['pr'])) == 'MERGED')
            # Read before the card, so a change made meanwhile is seen next time.
            mark = await asyncio.to_thread(_chat_mark, authority, row) if finished else None
            card = await _listed_card(authority, row, config)
            if card is None:
                continue
            card = await asyncio.to_thread(sessions.named_card, authority, card)
            if finished and card['status'] == 'done' and not project_board_archive.due(card, row):
                authority.__dict__.setdefault('_board_settled', {})[row['project_id'], row['id']] = (
                    time.monotonic() + _SETTLED_TTL, (tuple(row), config), mark, dict(card))
        cards.append(card)
    return cards


async def _listed_card(authority, row, config):
    lock = _lock(authority, (row['project_id'], row['id']))
    try:
        # Even a queued merge that is next to acquire this lock must not hold up a poll. A turn that
        # just ended is settling the card (``project_board_archive``): a moment later it is current.
        async with asyncio.timeout(_SETTLE_WAIT if project_board_archive.settling(authority, row) else 0):
            await lock.acquire()
    except TimeoutError:
        return board.card(row)
    try:
        return await _refresh(authority, row, config)
    finally:
        lock.release()


async def _refresh(authority, row, config):
    """The card as its chat and pull request stand now. The caller holds the card's lock."""
    observation = None
    if row['pr'] and row['status'] not in {'todo', 'triage'}:
        link = json.loads(row['pr'])
        if project_pull_request.stored_state(link) != 'MERGED':
            observation = project_board_inspections.observe(authority, link, config['base_branch'])
    card = await asyncio.to_thread(sessions.refresh, authority, row, config, observation)
    if card is not None and project_board_archive.due(card, row):
        await project_board_archive.follow(authority, row['project_id'], row['id'])
    return card


def _model_pick(request):
    model, provider = request.model.strip(), request.provider.strip()
    if not (model or provider):
        return None
    if request.action != 'triage' or not (model and provider):
        raise AuthorityRefusal('invalid_params', field='model')
    return {'model': model, 'provider': provider}


async def _act(connection, request):
    actor, authority = connection.actor, connection.authority
    pid, cid, action = request.project_id, request.id, request.action
    read = partial(_read, authority)
    row = await asyncio.to_thread(read, board.get, pid, cid)
    if not _own(actor, row) or (action == 'merge' and 'session:operator' not in actor.capabilities):
        raise AuthorityRefusal('permission_denied')
    board.require_revision(row, request.revision)
    if row['status'] not in _ACTION_STATES[action] or row['dismissed_at'] is not None:
        raise AuthorityRefusal('revision_conflict', detail='Refresh the project board')
    if action == 'dismiss':
        # A dismissed card never starts again: its files go with it.
        dismissed = await asyncio.to_thread(read, _change, row, dict(dismissed_at=board.now(), attachments=None))
        await asyncio.to_thread(files.discard, board.attachments(row), authority)
        return board.card(dismissed)
    ref = SessionRef(authority.profile_id, row['session_id']) if row['session_id'] else None
    if ref:
        authority.authorize(actor, ref, 'session:control')
    if action == 'merge':
        if ref is None:
            raise AuthorityRefusal('revision_conflict', detail='The linked chat is no longer available')
        if not request.expected_head_sha or not request.expected_base:
            raise AuthorityRefusal('invalid_params', detail='Confirm the reviewed head and base')
        live = authority.sessions[ref.session_id]
        async with live.claim_gate, live.mutation_lock:
            if authority._pending_rows(ref):
                raise AuthorityRefusal('session_busy')
            return await asyncio.to_thread(_merge, authority, row, request)
    if action == 'complete':
        # Mark done: the person, or the manager for them, read the result and there is nothing left to do.
        # It holds until this chat is sent something new. Idle work nobody called complete is In Progress.
        if ref and authority._handle(ref).execution_state == 'running':
            raise AuthorityRefusal('session_busy', detail='Respond to or stop the active turn first')
        seq = await asyncio.to_thread(sessions.latest_turn_seq, authority, row['session_id'])
        await asyncio.to_thread(clear_missed, authority, row['session_id'])
        return board.card(await asyncio.to_thread(read, _change, row, dict(
            status='done', completed_by='user', completed_seq=seq,
            reviewed_at=None if actor.transport_id == 'project_manager' else board.now())))
    if action == 'shelve':
        pending = getattr(authority, '_board_jobs', {}).get(row['attempt'])
        if pending is not None:
            pending.cancel()
        if ref is None:
            return board.card(await asyncio.to_thread(read, _change, row, dict(status='todo', detail=None)))
        return await _shelve(connection, ref, row)
    if not row['body'].strip():
        raise AuthorityRefusal('invalid_params', field='body')
    pick = _model_pick(request)
    prior = None
    if ref:
        handle = authority._handle(ref)
        if handle.execution_state == 'running':
            raise AuthorityRefusal('session_busy', detail='Respond to or stop the active turn first')
        if action == 'triage' and row['attempt']:
            # Stop may have committed To Do just before its owner exited. The durable
            # pause still fences claims and submits until this action replaces the attempt.
            live = authority.sessions[ref.session_id]
            async with live.claim_gate, live.mutation_lock:
                await _cancel_board_input(connection, ref, row['attempt'])
        prior = await asyncio.to_thread(authority_persistence(authority).admissions.latest_admission,
                                        session_id=ref.session_id, payload_marker='text')
    attempt = f'project-{uuid.uuid4().hex}'
    jobs = getattr(authority, '_board_jobs', None)
    if jobs is None:
        jobs = authority._board_jobs = {}
    # Record the task before yielding the revision write to a reader. It waits for this action's lock.
    task = asyncio.create_task(_launch(connection, pid, cid, attempt, pick))
    jobs[attempt] = task
    task.add_done_callback(lambda done: jobs.pop(attempt, None))
    changes = dict(status='triage', detail=None, attempt=attempt, prior_seq=prior.seq if prior else 0,
                   completed_by=None, completed_seq=None)
    if row['pr'] and (action == 'reopen' or project_pull_request.terminal_link(row['pr'])):
        changes['pr'] = None
    row = await asyncio.to_thread(read, _change, row, changes)
    return board.card(row)


def _merge(authority, row, request):
    def confirmed_config(db):
        board.require_revision(board.get(db, row['project_id'], row['id']), request.revision)
        return board.settings(db, row['project_id'])

    config = _read(authority, confirmed_config)

    def before_write():
        # Config and membership may change during preflight. No SQLite transaction spans a network call.
        if _read(authority, confirmed_config) != config:
            raise AuthorityRefusal('revision_conflict', detail='Project settings changed while checking the pull request')

    merged = project_pull_request.merge(json.loads(row['pr']), config, request.expected_head_sha,
                                        request.expected_base, before_write=before_write)
    verifying = merged['detail'] == project_pull_request.PENDING_VERIFICATION
    current = _read(authority, _change, row, dict(status='pr_open' if verifying else 'done',
                                                  detail=merged['detail'], pr=json.dumps(merged),
                                                  reviewed_at=None if verifying else board.now()))
    if verifying:
        raise AuthorityRefusal('github_unavailable', detail=merged['detail'])
    if (merged['base'], merged['head_sha']) != (request.expected_base, request.expected_head_sha):
        raise AuthorityRefusal('revision_conflict', detail=merged['detail'])
    return board.card(current)


async def _cancel_board_input(connection, ref, attempt):
    if attempt:
        ledger = authority_persistence(connection.authority).admissions
        # This UUID is private until the board admits it. A later submitter can
        # copy the visible request ID, but only the first matching receipt belongs to the board.
        matches = await asyncio.to_thread(ledger.match, request_id=attempt, session_id=ref.session_id)
        if matches and matches[0].status == 'queued':
            await connection.authority.cancel_queued(connection.actor, ref, matches[0].admission_id)


async def _shelve(connection, ref, row):
    authority = connection.authority
    live = authority.sessions[ref.session_id]
    async with live.claim_gate, live.mutation_lock:
        # Freeze queued input durably before releasing the same gates the FIFO uses to claim or admit it.
        row = await asyncio.to_thread(_read, authority, _change, row, dict(status='todo', detail=None))
        handle = authority._handle(ref)
        if handle.execution_state == 'running':
            try:
                await connection.interrupt(ref, {'execution_generation': handle.execution_generation, 'hold_queue': True})
            except AuthorityRefusal:
                if authority._handle(ref).execution_state == 'running':
                    await asyncio.to_thread(_read, authority, _change, row, dict(status='running', detail='Stop failed'))
                    raise
        # A queued board submission can be replaced by the edited draft. Preserve ordinary
        # queued follow-ups in the FIFO behind the durable Stop.
        await _cancel_board_input(connection, ref, row['attempt'])
    return board.card(row)


async def _session(connection, row):
    authority = connection.authority
    if row['session_id']:
        ref = SessionRef(authority.profile_id, row['session_id'])
        authority.authorize(connection.actor, ref, 'session:submit')
        await asyncio.to_thread(_require_project_session, authority, ref.session_id)
        return ref, row
    project = await asyncio.to_thread(_read, authority, projects_db.get_project, row['project_id'])
    if project is None:
        raise AuthorityRefusal('not_found')
    ref = await sessions.create_task_chat(authority, connection.actor, 'project-' + row['create_key'], project,
                                          client_local=connection.native_owner,
                                          desktop_local=getattr(connection.transport, 'desktop_local', False))
    row = await asyncio.to_thread(_link_session, authority, row, ref.session_id)
    return ref, row


async def _pin_model(connection, ref, pick):
    """The person's pick replaces automatic routing on the task's chat."""
    from gateway.session_assist import mark_manual
    from gateway.session_mutations import mutate_session
    authority = connection.authority
    record = await asyncio.to_thread(authority_persistence(authority).sessions.get, ref.session_id)
    await mutate_session(authority, connection.actor, ref, {
        'session_id': ref.session_id, 'request_id': f'board-model-{uuid.uuid4().hex}', 'operation': 'model',
        'expected_revision': record.runtime_revision, 'expected_generation': record.runtime_generation,
        'payload': pick})
    await asyncio.to_thread(mark_manual, authority, ref.session_id)


async def _launch(connection, pid, cid, attempt, pick=None):
    from gateway.session_assist import _frozen_route, _prepare
    authority = connection.authority
    key = (pid, cid)
    read = partial(_read, authority)
    try:
        async with async_owner_scope(authority):
            async with _lock(authority, key):
                row = await asyncio.to_thread(read, board.get, pid, cid)
                if (row['attempt'], row['status']) != (attempt, 'triage'):
                    return
                ref, row = await _session(connection, row)
                # Explicit retry also acknowledges a turn left unknown by a crashed owner.
                # The canonical resolution settles it before a new input can enter this FIFO.
                pending = await asyncio.to_thread(authority_persistence(authority).admissions.list, session_id=ref.session_id)
                for admission in pending:
                    if admission.status == 'unknown':
                        await authority.resolve_unknown(connection.actor, ref, admission.admission_id, admission.generation)
                # The card's files go with its text, as a session composer sends them.
                references, attachments = await files.stage_for_task(authority, ref.session_id, row)
                body = '\n\n'.join([row['body'], *references])
                if pick is not None:
                    await _pin_model(connection, ref, pick)
            params = await _prepare(connection, ref, {'text': body, 'submission_id': attempt},
                                    body, attempt, False, triage=pick is None)
            async with _lock(authority, key):
                row = await asyncio.to_thread(read, board.get, pid, cid)
                if (row['attempt'], row['status']) != (attempt, 'triage'):
                    return
                _, model, _ = await asyncio.to_thread(_frozen_route, authority, ref.session_id)
                payload = {'text': params['text'], **({'attachments': attachments} if attachments else {})}
                await authority.submit(connection.actor, Submission(attempt, ref, payload, 'queue'), resumes_hold=True)
                # The chat owns its own copies now.
                await asyncio.to_thread(read, _change, row, dict(status='running', model=model, detail=None,
                                                                 attachments=None))
                await asyncio.to_thread(files.discard, board.attachments(row), authority)
    except Exception as exc:  # a routing or admission failure is actionable on the original card
        logger.warning('Project triage failed for %s', cid, exc_info=True)
        async with _lock(authority, key):
            with sessions.database(authority) as db, write_txn(db):
                row = db.execute('SELECT * FROM project_cards WHERE project_id=? AND id=?', key).fetchone()
                if row and (row['attempt'], row['status']) == (attempt, 'triage'):
                    # He pressed start, so starting it again is his: say so, with the cause when there is one.
                    cause = f' ({exc.detail.rstrip(".")})' if isinstance(exc, AuthorityRefusal) and exc.detail else ''
                    detail = f'This task could not start{cause}. Retry it, or move it back to To Do.'
                    board.update(db, row, status='needs_you', detail=detail)
