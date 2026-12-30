"""Read-only native picker history; enumeration never adopts a transcript."""
import base64
import binascii
import hashlib
import json

from persistence.core.errors import AuthorityRefusal
from session_rules.legacy_local import client_history_row, validate_legacy_row

from gateway.owner_identity import same_owner
from gateway.session_persistence import authority_persistence, owner_rule
from gateway.session_route_recovery import _messaging_platform, mountable

# Local labels (a cron run is a canonical local session whose last viewer is its own fire).
_LOCAL_SOURCES = ('cli', 'tui', 'gui', 'desktop', 'local', 'cron')
_CURSOR_TAG = 'l1'
_CURSOR_MAX_CHARS = 1024
_QUERY_MAX_CHARS = 200
_BATCH = 200


def check_page_params(params):
    """``query`` and ``cursor`` filter and page the stored listing only; anything else is ``invalid_params``."""
    query, cursor = params.get('query'), params.get('cursor')
    if query is None and cursor is None:
        return
    if params.get('scope') != 'stored' or 'title' in params:
        raise AuthorityRefusal('invalid_params', field='cursor' if query is None else 'query')
    if query is not None and not (isinstance(query, str) and query.strip() and len(query) <= _QUERY_MAX_CHARS):
        raise AuthorityRefusal('invalid_params', field='query')
    if cursor is not None and not isinstance(cursor, str):
        raise AuthorityRefusal('invalid_params', field='cursor')


def _binding_digest(binding):
    """The filters a cursor pages, at a fixed size: a cursor must fit ``_CURSOR_MAX_CHARS`` whatever their length."""
    return hashlib.sha256(json.dumps(list(binding)).encode()).hexdigest()[:32]


def _encode_cursor(offset, binding):
    """*offset*: the storage offset of the first row no page has examined; *binding*: the filters it pages."""
    held = [_CURSOR_TAG, offset, _binding_digest(binding)]
    return base64.urlsafe_b64encode(json.dumps(held).encode()).decode().rstrip('=')


def _decode_cursor(cursor, binding):
    try:
        if len(cursor) > _CURSOR_MAX_CHARS:
            raise ValueError('cursor too long')
        tag, offset, held = json.loads(base64.urlsafe_b64decode(cursor + '=' * (-len(cursor) % 4)))
    except (TypeError, ValueError, binascii.Error):
        raise AuthorityRefusal('invalid_params', field='cursor') from None
    if (tag != _CURSOR_TAG or type(offset) is not int or not 0 <= offset < 2**63
            or held != _binding_digest(binding)):
        raise AuthorityRefusal('invalid_params', field='cursor')
    return offset


# Scheduler runs: a stored listing newest-first is flooded by them (thousands on a busy host), which
# pushes every conversation past the first pages. ``chats_only`` is the REST sidebar's ``exclude=cron``.
_AUTOMATED_SOURCES = ('cron',)


def _excluded_sources():
    """Main's picker listed every source but the internal ones; the API transport has its own restore.
    Plugin platforms are ``Platform`` pseudo-members enum iteration never yields, so the query
    excludes rather than enumerates, and each messaging row is judged by the cold mount's own check."""
    from persistence.conversation.sessions import INTERNAL_LISTING_SOURCES
    return (*INTERNAL_LISTING_SOURCES, 'api_server')


def _picker_row(row_id, row, tip, sid):
    return {'id': row_id, 'session_id': sid, 'resolved_id': sid, 'title': row.title or '',
            'source': tip.source, 'started_at': row.started_at,
            'message_count': row.message_count, 'model': tip.model,
            'archived': bool(row.archived or tip.archived), 'running': False}


def _own_profile(store):
    from persistence_assembly import store_owner_name
    return store_owner_name(store.scope.profile_dir) or 'default'


def _native_reader(authority, actor):
    """The native transport old local rows are offered to: the one that may resume (adopt) them."""
    return (getattr(authority, '_native_legacy_transports', {}).get(actor.transport_id) == actor
            and {'session:read', 'session:create'} <= actor.capabilities)


def stored_page_key(authority, actor, wanted):
    """What a stored page depends on besides the store: two callers with one key are shown the same rows. The
    transport counts only as whether it is the native one, the single thing the listing asks of it."""
    return (actor.subject, actor.profile_id, actor.capabilities, _native_reader(authority, actor),
            tuple(sorted(wanted.items())))


def legacy_readable(authority, actor, sid, *, known_row=None):
    """Whether this picker lists old local row *sid* (unadopted: no receipt, no route) to *actor*, so a
    read of it may show it without adopting it (``gateway/session_stored_reads.py``)."""
    from gateway.session_local_migration import legacy_row
    store = authority_persistence(authority)
    row = (known_row if known_row is not None and getattr(known_row, 'session_id', None) == sid
           else store.sessions.get(sid))
    if actor.profile_id != authority.profile_id or row is None or not _native_reader(authority, actor):
        return False
    rule = owner_rule()
    try:
        validate_legacy_row(_own_profile(store), legacy_row(row), subject=actor.subject, rule=rule)
        return store.bindings.authorize_history(session_id=sid, profile_id=actor.profile_id, subject=actor.subject,
                                                may_create='session:create' in actor.capabilities, owner=rule)
    except AuthorityRefusal as exc:
        if exc.reason not in {'not_found', 'permission_denied'}:
            raise
        return False


def _prefetch_batch_bindings(authority, store, rows, rule, legacy_row):
    """Fetch stored creation receipts for non-live local candidates in *rows* in one SQLite query."""
    batch_fn = getattr(store.bindings, 'receipts_batch', None)
    if not callable(batch_fn) or not rows:
        return None, ()
    owners = [
        entry.session.chat_id for entry in rows
        if entry.session.chat_id and entry.session.chat_id not in authority.sessions
        and entry.session.end_reason != 'compression'
        and (entry.session.source in _LOCAL_SOURCES or client_history_row(legacy_row(entry.session), rule))
    ]
    if not owners:
        return None, ()
    return batch_fn(owners), set(owners)


def _picker_cursor_binding(workspace, query, include_hidden, chats_only, picker, archived):
    if archived not in {'exclude', 'only', 'include'}:
        raise AuthorityRefusal('invalid_params', field='archived')
    return (
        workspace, query, include_hidden,
        *(('chats_only',) if chats_only else ()),
        *(('picker',) if picker else ()),
        *(('archived', archived) if archived != 'exclude' else ()),
    )


def _manager_links(store, query, *, picker, chats_only):
    """``(managers, link_query, links_manager)``: the profile's Project Managers, the exact-ID link a
    non-picker, non-chats-only query may resolve, and whether that link names a manager."""
    from gateway.session_project_manager import is_project_manager, manager_ids
    managers = manager_ids(store)
    link_query = query if not picker and not chats_only else None
    links_manager = bool(managers and link_query is not None and is_project_manager(
        store, link_query, bindings=dict.fromkeys(managers, True)))
    return managers, link_query, links_manager


def _lineage_tip(store, row):
    """``(session id, row)`` of the lineage tip a listed row resumes into (``row`` itself unless compressed)."""
    # Only a row ended by compression can have a continuation child (_CHAIN_STEP_SQL).
    if row.end_reason != 'compression':
        return row.session_id, row
    sid = store.lineage.tip(row.session_id)
    return sid, (store.sessions.get(sid) if sid != row.session_id else row)


def _listed_or_linked(managers, link_query, entry, sid, tip):
    """A Project Manager is not listed as a chat; the legacy non-picker exact-ID request still resolves
    links, including to managers."""
    from gateway.session_project_manager import listed_as_chat
    row = entry.session
    return (listed_as_chat(managers, row.session_id, entry.lineage_root_id, sid, tip.chat_id)
            or (link_query is not None and link_query in (row.session_id, sid, tip.chat_id)))


def stored_picker_sessions(authority, actor, *, limit, include_hidden=False, workspace=None, picker=False,
                           query=None, cursor=None, chats_only=False, archived='exclude'):
    """Offer legacy local rows only to the same native transport that may resume them.

    Canonical sessions still open are in the live feed. A stored query for their exact ID also
    includes them so session links can resolve while a turn is queued or running.
    Old local rows have no policy receipt until explicit resume; listing them must not claim or restore
    anything. *workspace*: only the folder's rows (``pantheon -c``'s rule). *picker*: each row carries the
    picker fields, from the columns the listing already read (``gateway/session_picker_fields.py``), and
    the listing is the whole chat list: canonical sessions open in some client (this one included) or
    running a turn are listed too, in the same activity order, with ``running`` set. A picker never
    merges the live feed (the desktop's sidebar), so without them a chat open in another window was
    missing from it (``session-list-open-v1``).
    *chats_only*: leave out scheduler (cron) runs. *query*: match titles, ids, or an indexed phrase
    in visible conversation messages. *cursor*: continue after
    the page that returned it; ``next_cursor`` is None once the storage listing is exhausted.
    """
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    binding = _picker_cursor_binding(workspace, query, include_hidden, chats_only, picker, archived)
    offset = _decode_cursor(cursor, binding) if cursor is not None else 0
    if not _native_reader(authority, actor):
        return {'sessions': [], 'scope': 'stored', 'next_cursor': None}
    from gateway.session_local_migration import legacy_row
    from persistence.conversation.sessions import SessionOrder, SessionQuery, SessionWindow
    store = authority_persistence(authority)
    own_profile = _own_profile(store)
    rule = owner_rule()
    managers, link_query, links_manager = _manager_links(store, query, picker=picker, chats_only=chats_only)
    if links_manager:
        include_hidden = True  # a session link to a (hidden) Project Manager still resolves
    listing = SessionQuery(
        exclude_sources=(*_excluded_sources(), *(_AUTOMATED_SOURCES if chats_only else ())),
        order=SessionOrder.LAST_ACTIVE,
        include_hidden=include_hidden,
        include_archived=archived in ('include', 'only'),
        archived_only=archived == 'only',
        require_user_message=picker,
        workspace_key=workspace,
        search_text=query,
        search_message_content=True,
    )
    sessions, seen, sources, exhausted = [], set(), [], False  # sources: (first row, current segment, listed row)
    # One cheap existence check up front avoids N per-row admissions queries when no turn is queued.
    has_pending_fn = getattr(store.admissions, 'has_pending', None)
    has_any_pending = has_pending_fn() if callable(has_pending_fn) else True
    # A search cursor must signal another readable hit. Otherwise a trailing unauthorized
    # match would turn the presence of next_cursor into a signal about that chat.
    page_limit = limit + int(query is not None)
    next_offset = offset
    while len(sessions) < page_limit:
        rows = store.sessions.list_sessions(listing, SessionWindow(limit=_BATCH, offset=offset), compact_rows=True)
        end = offset + len(rows)
        prefetched_bindings, prefetched_owners = _prefetch_batch_bindings(authority, store, rows, rule, legacy_row)
        for entry in rows:
            if len(sessions) == limit:
                next_offset = offset
            offset += 1
            row = entry.session
            local = row.source in _LOCAL_SOURCES or client_history_row(legacy_row(row), rule)
            if not local and _messaging_platform(row.source) is None:
                continue  # neither a local nor a messaging label (acp, unknown, ...): nothing this picker resumes
            sid, tip = _lineage_tip(store, row)
            if tip is None or not _listed_or_linked(managers, link_query, entry, sid, tip):
                continue
            if not local:
                # A messaging conversation, under its lineage root (the cold mount; the listing
                # projects a compressed lineage onto its tip): this profile's rows the mount opens.
                root = entry.lineage_root_id or row.session_id
                if (row.profile_name in (None, '', own_profile) and mountable(authority, root)
                        and root not in seen):
                    seen.add(root)
                    sessions.append(_picker_row(root, row, tip, root))
                    sources.append((root, sid, entry))
                if len(sessions) == page_limit:
                    break
                continue
            include_open = picker or (query is not None and query == tip.chat_id)
            closed = _closed_local_session(
                authority, actor, row, tip, include_open=include_open, has_any_pending=has_any_pending,
                prefetched_bindings=prefetched_bindings, prefetched_owners=prefetched_owners)
            if closed is not None:
                if closed['id'] not in seen:
                    seen.add(closed['id'])
                    sessions.append(closed)
                    sources.append((closed['id'], sid, entry))
                if len(sessions) == page_limit:
                    break
                continue
            if not legacy_readable(authority, actor, sid, known_row=tip):
                continue
            sessions.append(_picker_row(row.session_id, row, tip, sid))
            sources.append((entry.lineage_root_id or row.session_id, sid, entry))
            if len(sessions) == page_limit:
                break
        if len(rows) < _BATCH:
            exhausted = offset == end
            break
    if len(sessions) > limit:
        sessions.pop()
        sources.pop()
        offset, exhausted = next_offset, False
    if picker and sessions:
        from gateway.session_picker_fields import fill_picker_fields
        fill_picker_fields(store, [(row, *source) for row, source in zip(sessions, sources)])
    return {'sessions': sessions, 'scope': 'stored',
            'next_cursor': None if exhausted else _encode_cursor(offset, binding)}


def _closed_local_session(authority, actor, row, tip, *, include_open=False, has_any_pending=True,
                          prefetched_bindings=None, prefetched_owners=()):
    """A canonical local session (created here, or adopted from main) its last viewer closed: main's
    picker listed it as resumable. None for anything else, including a session another principal owns.
    *include_open*: also one still open (viewed, or running a turn), as the actor may read it."""
    from gateway.session_contract import SessionRef
    from gateway.session_local_close import closed_and_unviewed
    owner = tip.chat_id
    live = authority.sessions.get(owner) if owner else None
    running = False
    if live is None:
        if not owner or not _stored_closed(
            authority, actor, owner, require_ended=not include_open,
            known_row=tip, has_any_pending=has_any_pending,
            prefetched_bindings=prefetched_bindings, prefetched_owners=prefetched_owners,
        ):
            return None
    else:
        ref = SessionRef(authority.profile_id, owner)
        try:
            authority.authorize(actor, ref, 'session:read')
            if include_open:
                # When include_open=True, closed_and_unviewed never rejects the row and can only
                # be True when execution_state == 'idle', so running == (execution_state != 'idle').
                if not has_any_pending and not getattr(live, 'settling', None):
                    if tip.session_id != owner and authority_persistence(authority).sessions.get(owner) is None:
                        return None
                    running = False
                else:
                    handle = authority._handle(ref)
                    running = handle.execution_state != 'idle'
            else:
                handle = authority._handle(ref)
                if not closed_and_unviewed(authority, owner, handle):
                    return None
        except AuthorityRefusal:
            return None
    return {'id': owner, 'session_id': owner, 'resolved_id': owner, 'title': tip.title or row.title or '',
            'source': tip.source, 'started_at': row.started_at,
            'message_count': row.message_count, 'model': tip.model,
            'archived': bool(row.archived or tip.archived), 'running': running}


def _stored_closed(authority, actor, owner, *, require_ended=True, known_row=None, has_any_pending=True,
                   prefetched_bindings=None, prefetched_owners=()):
    """Boot leaves an ended session unrestored and a listing never restores one (a worker thread): judge
    its stored receipt as ``authorize`` and ``closed_and_unviewed`` would after a restore. No viewer.
    The stored receipt is judged by the checks a restore runs on it (``restorable_receipt``); the
    restore's live route check (another session on its route) stays the restore's."""
    from gateway.session_local_recovery import restorable_receipt
    if actor.profile_id != authority.profile_id or 'session:read' not in actor.capabilities:
        return False
    store = authority_persistence(authority)
    known_binding = None
    if prefetched_bindings is not None and owner in prefetched_owners:
        known_binding = prefetched_bindings.get(owner)
        if known_binding is None:
            return False
    try:
        receipt, entry = restorable_receipt(authority, owner, known_row=known_row, known_binding=known_binding)
        row = (known_row if known_row is not None and getattr(known_row, 'session_id', None) == entry.session_id
               else store.sessions.get(entry.session_id))
    except (KeyError, TypeError, ValueError, AttributeError):
        return False
    return ((same_owner(receipt['principal_id'], actor.subject) or 'session:operator' in actor.capabilities)
            and row is not None and (row.ended_at is not None or not require_ended)
            and (not has_any_pending or not store.admissions.list(session_id=owner)))
