"""Restore only private, profile-bound local policy into the existing authority."""
import asyncio
import contextlib
import json
import logging
import threading
from collections import OrderedDict
from dataclasses import dataclass, field
from typing import Any, Optional

from gateway.config import Platform
from gateway.session import SessionEntry, SessionSource, _session_key_namespace
from gateway.session_contract import SessionRef
from gateway.session_persistence import authority_persistence
from persistence.authority.bindings import local_session_id
from persistence.core.errors import AuthorityRefusal
from session_rules.turns import HOME_HISTORY_DIGEST

# Every pre-multiplex standalone gateway wrote its local receipts under the default namespace,
# whatever profile it was launched as. The suffix after this prefix is the receipt's own chat.
_LEGACY_LOCAL_PREFIX = 'agent:main:local:'
_LEGACY_NAMESPACE = 'agent:main'


def local_adapter_map(authority):
    """The adapter map a LOCAL session of *authority* lives in: ``runner.adapters`` for the launch
    profile, ``runner._profile_adapters[name]`` for a served secondary (its routed home, so
    ``_adapter_for_source`` / ``_adapters_for_profile`` resolve the right transport)."""
    runner = authority.runner
    registry = getattr(runner, 'session_authorities', None)
    name = registry.profile_name(authority) if registry is not None else None
    if name is None:
        return runner.adapters
    profile_adapters = getattr(runner, '_profile_adapters', None)
    if profile_adapters is None:
        profile_adapters = runner._profile_adapters = {}
    return profile_adapters.setdefault(name, {})


def local_adapter(authority):
    """The LOCAL adapter *authority*'s local sessions, and the conversations its chats moved past
    (gateway/session_detached.py), deliver through: created on first use."""
    adapters = local_adapter_map(authority)
    if (adapter := adapters.get(Platform.LOCAL)) is None:
        from gateway.session_local import LocalSessionAdapter
        adapter = adapters[Platform.LOCAL] = LocalSessionAdapter(authority)
    return adapter


def local_source(authority, chat_id, user_id):
    """LOCAL SessionSource for a session owned by *authority*. A served secondary's local sessions
    carry its profile so ``build_session_key`` namespaces them (``agent:<name>:local:...``) and the
    SessionStore writes their rows to that profile's ``state.db``, not the launch store."""
    source = SessionSource(platform=Platform.LOCAL, chat_id=chat_id, user_id=user_id, chat_type='dm')
    registry = getattr(authority.runner, 'session_authorities', None)
    name = registry.profile_name(authority) if registry is not None else None
    if name is not None:
        source.profile = name
    return source


def _refused_check(exc):
    """``<reason[field: detail] at <function>:<line>``: where a receipt check raised, and why, followed
    through every chained ``__cause__`` (``restore_policy`` and ``local_receipt`` wrap the check
    that failed into a bare ``storage_unavailable``). A refusal that names its field shows it here,
    so the log identifies the check rather than only its line (#148540)."""
    import traceback
    frames = traceback.extract_tb(exc.__traceback__)
    cause = exc.reason if isinstance(exc, AuthorityRefusal) else f'{type(exc).__name__}: {exc}'
    if isinstance(exc, AuthorityRefusal) and exc.field:
        cause += f'[{exc.field}]' + (f': {exc.detail}' if exc.detail else '')
    where = f' at {frames[-1].name}:{frames[-1].lineno}' if frames else ''
    chained = f', caused by {_refused_check(exc.__cause__)}' if exc.__cause__ is not None else ''
    return f'{cause}{where}{chained}'


class _ReceiptRefused(AuthorityRefusal):
    """A refused receipt ``restore_local_session`` already logged with its failing check."""


class _CatchUpPending(AuthorityRefusal):
    """The receipt's compression catch-up is committing in a worker; this restore is refused."""


def _stored_receipt(authority, sid, *, binding=None):
    """*sid*'s stored creation receipt as a dict (``legacy_session_id`` only on an adopted legacy row)."""
    if binding is None:
        binding = authority_persistence(authority).bindings.receipt(sid)
    receipt = {'profile_id': binding.profile_id, 'principal_id': binding.principal_id, 'request_id': binding.request_id,
               'session_id': binding.session_id, 'route': binding.route, 'entry': binding.entry,
               'policy': binding.policy, 'lineage': list(binding.lineage)}
    if binding.legacy_session_id is not None:
        receipt['legacy_session_id'] = binding.legacy_session_id
    return receipt


def _with_untracked_compression(authority, sid, receipt):
    """*receipt*, after recording compression steps an older build published past its tip (#140060).

    The catch-up writes, so it never runs on the owner loop: a contended writer there would stall every
    profile the loop serves. The async restore paths commit it in a worker first
    (``session_local_adoption``); a sync restore on the loop that still finds it hands it to a tracked
    worker, which publishes the session once it commits, and refuses this read.
    """
    from gateway.session_local_adoption import _adopt, _binding, on_owner_loop, schedule_adoption
    if not authority_persistence(authority).bindings.compression_adoptable(_binding(receipt)):
        return receipt
    if on_owner_loop():
        schedule_adoption(authority, sid, receipt)
        raise _CatchUpPending('storage_unavailable')
    _adopt(authority, sid, receipt)
    return _stored_receipt(authority, sid)


def _promote_legacy_local_route(receipt, source, route):
    """Rewrite a standalone gateway's legacy local route to *source*'s profile namespace.

    Any profile that ran standalone before the host multiplexed wrote ``agent:main:local:<suffix>``,
    not only the profile literally named ``main``. The receipt is promoted only when the current
    authority's route is its exact namespaced twin and the receipt still agrees with itself: the
    suffix must be identical, ``entry.session_key`` must be that same legacy route, and an explicit
    origin profile must be the default (what standalone wrote) or already this profile. A receipt
    for a different chat, profile or route therefore still refuses.
    """
    profile = getattr(source, 'profile', None)
    legacy_route = receipt.get('route')
    if not profile or profile == 'default' or not isinstance(legacy_route, str):
        return False
    if not legacy_route.startswith(_LEGACY_LOCAL_PREFIX):
        return False
    if route != _session_key_namespace(profile) + legacy_route[len(_LEGACY_NAMESPACE):]:
        return False
    entry = receipt.get('entry')
    if not isinstance(entry, dict) or entry.get('session_key') != legacy_route:
        return False
    origin = entry.get('origin')
    if isinstance(origin, dict):
        if origin.get('profile') not in (None, '', 'default', profile):
            return False
        origin['profile'] = profile
    entry['session_key'] = route
    receipt['route'] = route
    return True


def _checked_entry(authority, receipt, source, route, *, known_row=None):
    """*receipt*'s entry, once its route, origin and stored identity are this authority's."""
    if receipt['route'] != route and not _promote_legacy_local_route(receipt, source, route):
        raise ValueError('route mismatch')
    entry = SessionEntry.from_dict(receipt['entry'])
    # Older local receipts omitted the served profile from the origin. The receipt's
    # route already matched this authority; fill only that absent field,
    # never accept an explicitly different profile or change the durable route.
    if entry.origin is None:
        raise ValueError('entry mismatch')
    if 'profile' not in receipt['entry']['origin']:
        entry.origin.profile = source.profile
    if (entry.session_key != route
            or entry.origin.to_dict() != source.to_dict()):
        raise ValueError('entry mismatch')
    row = (known_row if known_row is not None and getattr(known_row, 'session_id', None) == entry.session_id
           else authority_persistence(authority).sessions.get(entry.session_id))
    if row is None or (row.session_key, row.chat_id, row.user_id) != (route, source.chat_id, source.user_id):
        raise ValueError('stored identity mismatch')
    return entry


def owned_receipt(authority, sid, *, known_row=None, known_binding=None):
    """*sid*'s stored receipt with its LOCAL source, route and entry, once all are this owner's.

    The receipt's ``profile_id`` is the home path that minted it, kept as stored: the session id
    hashes it (``local_session_id``; a legacy-adopted receipt is bound by its route alone), so a
    store that moved with its profile (another machine, a moved home) still owns its rows. Its
    owner is this store; the route namespace binds the profile."""
    receipt = _stored_receipt(authority, sid, binding=known_binding)
    chat_id = (receipt['legacy_session_id'] if 'legacy_session_id' in receipt else
               local_session_id(receipt['profile_id'], receipt['principal_id'], receipt['request_id']))
    if receipt['session_id'] != sid or sid != chat_id:
        raise ValueError('identity mismatch')
    source = local_source(authority, chat_id, receipt['principal_id'])
    route = authority.runner.session_store._generate_session_key(source)
    return receipt, source, route, _checked_entry(authority, receipt, source, route, known_row=known_row)


def restorable_receipt(authority, sid, *, known_row=None, known_binding=None):
    """*sid*'s receipt and entry once ``restore_local_session``'s checks on the stored receipt pass,
    judged read-only: ``owned_receipt`` plus the stored policy and lineage. A compression catch-up
    still to adopt is judged as the restore would commit it (``bindings.restorable``)."""
    from gateway.session_local_adoption import _binding
    from gateway.session_policy import restore_policy
    receipt, source, route, entry = owned_receipt(authority, sid, known_row=known_row, known_binding=known_binding)
    restore_policy(receipt['policy'])
    # Fast path: single-segment native receipt whose known row was not ended by compression cannot
    # have a continuation child (_CHAIN_STEP_SQL requires parent.end_reason = 'compression') and
    # has already passed local_session_id + lineage root/tip invariants in owned_receipt.
    lineage = receipt.get('lineage', [sid])
    if (known_row is not None
            and getattr(known_row, 'session_id', None) == entry.session_id
            and getattr(known_row, 'end_reason', None) != 'compression'
            and 'legacy_session_id' not in receipt
            and isinstance(lineage, list) and lineage == [sid] and entry.session_id == sid):
        return receipt, entry
    judged = authority_persistence(authority).bindings.restorable(_binding(receipt))
    if judged.current_target == receipt['entry']['session_id']:
        return receipt, entry
    receipt = dict(receipt, entry=dict(judged.entry), lineage=list(judged.lineage))
    # Outside the read: _checked_entry reads the stored row itself.
    return receipt, _checked_entry(authority, receipt, source, route, known_row=known_row)


def _stray_route_target(authority, receipt, session_id):
    """*session_id* is a replacement the SessionStore's stale-route self-heal minted on this local
    route before #140642: outside the receipt's lineage, never admitted, no transcript. The receipt
    is the route's truth, so restoring it drops that entry instead of refusing the conversation
    forever (``admission_conflict`` on every resume). Anything with history or ledger rows still
    refuses: it is not provably a stray."""
    if not session_id or session_id in receipt.get('lineage', [receipt['session_id']]):
        return False
    if authority_persistence(authority).bindings.target_has_history(session_id):
        return False
    logging.getLogger(__name__).warning(
        'Local route for %s named an empty replacement %s outside its lineage; restoring the receipt target',
        receipt['session_id'], session_id)
    return True


def prepare_local_session(authority, sid, *, catch_up=True):
    """Blocking receipt validation, with no live-session publication.

    Startup uses ``catch_up=False``: any intervening compression is handed back to the
    coordinator, never adopted as an untracked write merely because this is a worker.
    """
    from gateway.session_policy import restore_policy
    try:
        # The catch-up writes, so the receipt as stored must already be this owner's (#140060).
        receipt, source, route, entry = owned_receipt(authority, sid)
        adopted = _with_untracked_compression(authority, sid, receipt) if catch_up else receipt
        policy = restore_policy(adopted['policy'])
        if adopted is not receipt:  # re-read after a catch-up: check the copy that will be served
            receipt, entry = adopted, _checked_entry(authority, adopted, source, route)
        from gateway.session_local_adoption import _binding
        bindings, binding = authority_persistence(authority).bindings, _binding(receipt)
        if not catch_up and bindings.compression_adoptable(binding):
            raise _CatchUpPending('storage_unavailable')
        bindings.validate_lineage(binding)
    except _CatchUpPending:
        raise
    except (KeyError, TypeError, ValueError, AttributeError) as exc:
        # The client only sees the bounded code: gateway.log names the check that refused (#140099).
        logging.getLogger(__name__).warning('Local session %s receipt refused: %s', sid, _refused_check(exc))
        if isinstance(exc, AuthorityRefusal):
            raise _ReceiptRefused(exc.reason, field=exc.field, detail=exc.detail) from exc
        raise _ReceiptRefused('storage_unavailable') from exc
    return receipt, source, route, entry, policy


def restore_local_session(authority, sid):
    prepared = prepare_local_session(authority, sid)
    return publish_local_session(authority, sid, prepared)


def publish_local_session(authority, sid, prepared, *, route_proof=None):
    """Publish on the owner loop. Startup supplies a locked, read-only route proof."""
    from gateway.session_authority import LiveSession
    from gateway.session_local import LocalSessionAdapter
    receipt, source, route, entry, policy = prepared
    chat_id, target, store = source.chat_id, entry.session_id, authority.runner.session_store
    adapter = local_adapter(authority)
    if not isinstance(adapter, LocalSessionAdapter) or adapter.authority is not authority:
        raise AuthorityRefusal('runtime_draining')
    live = authority.sessions.get(sid)
    from gateway.session_history_mount import is_history_mount
    if live is None or is_history_mount(live):
        source = adapter.kept_source(source)
        with _proven_route(authority, store, route, receipt, route_proof) as (current, stray):
            if current is not None and current.session_id != target:
                if not stray:
                    raise AuthorityRefusal('admission_conflict')
                current = None
            # The receipt is the creation copy; a persisted entry for the same target keeps the
            # route's explicit ``/yolo`` toggle (an OFF over a ``--yolo`` launch must survive a
            # cold restore). An untoggled entry stays None and keeps following the launch policy.
            if current is not None:
                entry.yolo = current.yolo
            entry.origin = source
            _publish_local_route_locked(store, entry)
        adapter.policies[chat_id] = policy
        if live is None:
            authority.sessions[sid] = LiveSession(source, route)
            authority.retired_local.discard(sid)  # back in memory (session_retirement)
        else:
            # A read-only view opened before the adoption (a metadata read, another viewer) becomes the
            # adopted conversation in place, so its viewers keep their subscriptions (as restore_api_session).
            live.source, live.route = source, route
        adapter.register_source(source)
    elif (not adapter.authorize_source(live.source)
          or live.source.to_dict() != source.to_dict()
          or adapter.policies.get(chat_id) != policy):
        raise AuthorityRefusal('storage_unavailable')
    elif _route_already_restored(store, route, target, receipt.get('lineage', [sid])):
        pass  # every claim of a live session lands here: no write, so no wait on the store lock
    else:
        with _proven_route(authority, store, route, receipt, route_proof) as (current, stray):
            if current is None:
                # A route the loaded store cannot see (an older release's scope, a pruned row) is the
                # receipt's to rebuild, as on a cold restore: refusing wedges every claim until a restart.
                entry.origin = source
                _publish_local_route_locked(store, entry)
            elif current.session_id not in receipt.get('lineage', [sid]) and not stray:
                raise AuthorityRefusal('admission_conflict')
            else:
                current.session_id = target
                _publish_local_route_locked(store, current)
    return SessionRef(authority.profile_id, sid)


def _route_snapshot(store, route):
    entry = store._entries.get(route)
    return None if entry is None else (entry.session_id, entry.origin.to_dict() if entry.origin else None)


def prove_route(authority, store, route, receipt):
    """``(route snapshot, stray verdict)`` for *route*, both read off ``store._lock``: loading the
    index and the stray check read state.db. The holder of the lock re-checks the snapshot."""
    store._ensure_loaded()
    with store._lock:
        snapshot = _route_snapshot(store, route)
    return snapshot, snapshot is not None and _stray_route_target(authority, receipt, snapshot[0])


@contextlib.contextmanager
def _proven_route(authority, store, route, receipt, proof):
    """Hold ``store._lock`` over the body with *route*'s entry and its stray verdict. Startup passes
    the *proof* it took and re-checked under the lock it already holds; otherwise the proof is taken
    off the lock and taken again whenever the route moved before the lock was won."""
    if proof is not None:
        yield store._entries.get(route), proof[1]
        return
    while True:
        snapshot, stray = prove_route(authority, store, route, receipt)
        with store._lock:
            if _route_snapshot(store, route) == snapshot:
                yield store._entries.get(route), stray
                return


def _publish_local_route_locked(store, entry):
    """Publish a local route through the store's persistence fence (``store._lock`` held): a turn-marker
    or prompt-pin write still running for the previous route then writes this one back instead of
    overwriting it."""
    store._publish_route_locked(entry, json.dumps(entry.to_dict()))


def _route_already_restored(store, route, target, lineage):
    """The loaded route already names *target*, a lineage member: the locked branch would only
    re-assign the same id. Read without ``store._lock`` (one dict lookup, atomic under the GIL), so
    a claim on the loop never waits for it. Any other shape takes the lock and is re-checked there."""
    current = store._entries.get(route)
    return current is not None and current.session_id == target and target in lineage


def transcript_target(authority, ref):
    """The current physical transcript of logical *ref* (a local receipt's entry, else the tip)."""
    live = authority.sessions[ref.session_id]
    if live.source is not None and live.source.platform == Platform.LOCAL:
        restore_local_session(authority, ref.session_id)
    return stored_transcript_target(authority, ref, live)


def stored_transcript_target(authority, ref, live):
    """``transcript_target`` of an already restored *live* session: storage reads only, so a worker may
    call it."""
    if live.source is not None and live.source.platform == Platform.LOCAL:
        return authority_persistence(authority).bindings.receipt(ref.session_id).current_target
    return authority.physical_target(ref)


# A resume reply's rows reach Ink twice (``messages`` and ``display_messages``). Archived rows are display-only
# and fill only what the live rows leave of this budget, so they keep the reply well under the gateway clients'
# 8 MiB WebSocket frame cap (``hermes_cli/gateway_client.py``) and never push a reply main could send past it.
# Live rows are never dropped.
RESUME_HISTORY_BYTES = 3 * 1024 * 1024


def _live_rows(store, target):
    """Live rows for viewers, with durable row IDs for client actions."""
    from persistence.conversation.messages import ConversationRequest
    return [row.as_openai_message() for row in store.messages.read_conversation(
        target, ConversationRequest(include_row_ids=True)) if row.display_kind != HOME_HISTORY_DIGEST]


@dataclass
class PreparedRows:
    """One read of physical *target*'s resume history. *fingerprint* (``display_fingerprint``, read before the
    rows) is what the rows are still valid for; ``None`` when the store has no fingerprint (no reuse).
    Also caches the merged history tuple and display projections derived from it while the fingerprint holds."""
    fingerprint: Optional[tuple]
    live_rows: list
    live: set
    display: list
    truncated: bool
    merged_history: Optional[tuple] = None
    projections: dict[Any, Any] = field(default_factory=dict)
    lock: threading.Lock = field(default_factory=threading.Lock)


# Resume history read for a target, reused while the store's display fingerprint for it holds (any write that a
# read would see moves it): a warm resume (a reopened chat, a client restart, a reconnect) reads no rows. Bounded
# by entries and by rows held; the rows are shared, read-only, by every resume that takes them.
_PREPARED_ENTRIES = 16
_PREPARED_ROWS = 20_000  # ~2.5 KB a row held (live and display rows of a 2,000-row chat: ~5 MB)
_prepared: "OrderedDict[tuple, PreparedRows]" = OrderedDict()
_prepared_lock = threading.Lock()
# Reads in flight per key: a resume arriving while a warm reads its chat waits for that read.
_reading: dict[tuple, threading.Event] = {}
_warming = threading.Lock()  # one warm pass at a time
WARM_RECENT = 6


def _fingerprint(store, target):
    fingerprint = getattr(store.messages, 'display_fingerprint', None)
    return fingerprint(target) if callable(fingerprint) else None


def prepared_rows(store, target) -> PreparedRows:
    """``display_rows`` of physical *target* with the live rows it read, from the cache while it is current."""
    from storage_limits import resolved_max_resume_messages
    limit = resolved_max_resume_messages()
    fingerprint = _fingerprint(store, target)  # before the rows: a write after it moves the next one
    key = (repr(getattr(store, 'scope', None)), target, limit)
    if fingerprint is None:
        return _read_prepared(store, target, limit, None)

    def current():
        with _prepared_lock:
            hit = _prepared.get(key)
            if hit is not None and hit.fingerprint == fingerprint:
                _prepared.move_to_end(key)
                return hit, None
            reading = _reading.get(key)
            if reading is None:
                _reading[key] = threading.Event()
            return None, reading

    hit, reading = current()
    if hit is not None:
        return hit
    if reading is not None:  # another thread is reading this chat now: its rows, if still current
        reading.wait(timeout=10)
        hit, reading = current()
        if hit is not None:
            return hit
        if reading is not None:  # still (or again) someone else's read: read without the cache
            return _read_prepared(store, target, limit, fingerprint)
    try:
        prepared = _read_prepared(store, target, limit, fingerprint)
        with _prepared_lock:
            _prepared[key] = prepared
            _prepared.move_to_end(key)
            while len(_prepared) > _PREPARED_ENTRIES or (
                    len(_prepared) > 1 and sum(len(e.live_rows) + len(e.display) for e in _prepared.values()) > _PREPARED_ROWS):
                _prepared.popitem(last=False)
        return prepared
    finally:
        with _prepared_lock:
            done = _reading.pop(key, None)
        if done is not None:
            done.set()


def _read_prepared(store, target, limit, fingerprint) -> PreparedRows:
    from persistence.conversation.messages import ConversationRequest, ResumeTooLarge, TranscriptView
    live_rows = _live_rows(store, target)
    live = {row['_row_id'] for row in live_rows}
    try:
        store.messages.assert_resume_safe(target, max_messages=limit)
    except ResumeTooLarge:
        return PreparedRows(fingerprint, live_rows, live, [], False)
    kept, truncated = _fit_archive(live_rows, [row.as_openai_message() for row in store.messages.read_conversation(
        target, ConversationRequest(view=TranscriptView.DISPLAY, include_lineage=True, include_row_ids=True))])
    return PreparedRows(fingerprint, live_rows, live, kept, truncated)


def _receipt_target(store, names):
    """The physical transcript a local chat's stored receipt names, trying each of *names*, else ``None``."""
    for name in dict.fromkeys(name for name in names if name):
        try:
            target = store.bindings.receipt(name).current_target
        except Exception:  # health: allow BLE001 -- no receipt (not a local chat) or an unreadable one
            continue
        if target:
            return target
    return None


def warm_recent(authority, rows) -> None:
    """Worker: read ahead the resume history and display projection of the first ``WARM_RECENT``
    local chats a sidebar listing shows (*rows*: each one's ``(session_id, resolved_id)``), the ones
    a user opens next, into the cache a resume takes while it is current. Storage reads only: the
    physical target comes from the chat's stored receipt and no route is restored."""
    if not _warming.acquire(blocking=False):
        return
    try:
        from gateway.session_resume_cache import warm_projection
        store = authority_persistence(authority)
        for names in list(rows)[:WARM_RECENT]:
            try:
                target = _receipt_target(store, names)
                if target:
                    prepared = prepared_rows(store, target)
                    sid = next((n for n in names if n), None)
                    if sid:
                        warm_projection(authority, sid, prepared)
            except Exception:  # health: allow BLE001 -- a read-ahead never fails anything; the resume reads it
                logging.getLogger(__name__).debug('resume history read-ahead failed for %s', names, exc_info=True)
    finally:
        _warming.release()


def display_rows(store, target):
    """``(live row ids, display rows, truncated)`` of physical *target*, the live ids read first
    (``local_history``'s fence). The display rows are the compression lineage as main's resume and the
    REST transcript show it: every live row, and the newest compaction-archived rows that fit what the
    live rows leave of ``RESUME_HISTORY_BYTES`` (``truncated`` when older ones were left out). A lineage
    over the resume cap shows only the live rows."""
    prepared = prepared_rows(store, target)
    return prepared.live, prepared.display, prepared.truncated


def _fit_archive(live_rows, display):
    """``(display rows kept, truncated)``: every live row of *display*, and its newest archived rows that fit
    what *live_rows* leave of ``RESUME_HISTORY_BYTES``. The live rows are sized only once an archived row needs
    the budget (a lineage without archived rows keeps every row, so nothing is measured)."""
    live = {row['_row_id'] for row in live_rows}
    kept, used, truncated = [], None, False
    for row in reversed(display):
        if row['_row_id'] not in live:
            if used is None:
                used = sum(len(json.dumps(live_row, default=str)) for live_row in live_rows)
            used += len(json.dumps(row, default=str))
            truncated = truncated or used > RESUME_HISTORY_BYTES
            if truncated:
                continue
        kept.append(row)
    return kept[::-1], truncated


async def prepare_history(authority, ref):
    """``local_history``'s lineage read, off the owner loop; the locked part re-reads only the live tip, and
    not even that while the store's fingerprint for it holds. ``prepared_rows`` is storage reads plus the
    in-process resume-history cache and the resume limit, so it runs on the store's own pool: an attach never
    queues behind slow work on asyncio.to_thread's shared one."""
    target = transcript_target(authority, ref)
    store = authority_persistence(authority)
    return target, await store.aio.call(prepared_rows, store, target)


def omitted_history_state(store, target):
    """``(todo_state, message_count)`` of a resume that omits its transcript: the physical *target*'s stored
    count and its todo plan, read through the storage handle *store*. Skips the display-row lineage read; the
    todo lookup still walks the lineage's todo rows (removed ones included, so an undone plan stays gone)."""
    from tui_gateway.tool_progress import _todo_state_from_db
    row = store.sessions.get(target)
    if row is None:  # deleted since the attach resolved it
        raise AuthorityRefusal('not_found')
    return _todo_state_from_db(store, target), int(row.message_count or 0)


def _merge_live_in_stored_order(display, live):
    """The live rows in stored (``row_id``) order, each archived display row placed before the live
    row it preceded in display order.

    Display deduplication keeps a carried message at its FIRST copy's position, so after a rotated
    compression the copied tail sits before the new summary. Clients take the live rows of a resume
    as the transcript (the CLI's ``conversation_history``, ``/undo``'s prefix, rollback, ACP replay),
    so the live subsequence must be the stored one; archived rows only anchor between live rows."""
    current = {row['_row_id'] for row in live}
    groups, pending, shown = [], [], 0
    for row in display:
        if row['_row_id'] in current:
            groups.append(pending)
            pending, shown = [], shown + 1
        else:
            pending.append({**row, 'archived': True})
    shown_ids = {row['_row_id'] for row in display} & current
    rows, seen = [], 0
    for row in sorted(live, key=lambda r: r['_row_id']):
        if row['_row_id'] in shown_ids:
            rows.extend(groups[seen])
            seen += 1
        rows.append(row)
    return rows + pending


def merged_prepared_history(prepared: PreparedRows) -> tuple:
    """Build (and cache on *prepared*) the immutable merged history tuple for a fingerprint hit."""
    cached = prepared.merged_history
    if cached is not None:
        return cached
    with prepared.lock:
        if prepared.merged_history is not None:
            return prepared.merged_history
        merged = _merge_live_in_stored_order(prepared.display, prepared.live_rows)
        rows = [{**{k: v for k, v in row.items() if k != '_row_id'}, 'row_id': row['_row_id']}
                for row in merged]
        if prepared.truncated and rows:
            rows[0]['archived_truncated'] = True
        result = tuple(rows)
        prepared.merged_history = result
    from gateway.session_resume_cache import register_prepared_history
    register_prepared_history(result, prepared)
    return result


def local_history(authority, ref, prepared=None, *, target=None, as_tuple: bool = False):
    """Display history of logical *ref*: every stored row the user saw, in display order.

    A row outside the current physical transcript's active set (summarized away by a compression)
    carries ``archived: true``: it is shown, never live, so no undo, retry or rewind may target it.
    The rows without it are exactly the live transcript's, so a client choosing among live rows sees
    what it saw before. That includes a micro-compaction merge (``display_metadata.model_only``): its
    originals are the archived rows renderers show, so renderers skip the merge itself.

    Each row carries its durable ``messages.id`` as ``row_id`` (the ``TranscriptMessage`` field
    Desktop hydration and the legacy ``session.history`` already use): a ``session.mutate`` rewind
    addresses its ``target_message_id`` by it, so a snapshot without it leaves no way to undo/retry.
    *prepared* (``prepare_history``) is kept while every row it read as live still is; a rewind or
    compaction since then re-reads the lineage here. When the byte budget left older archived rows out
    (``display_rows``), the first row carries ``archived_truncated: true``. *target*: the physical
    transcript the caller already resolved (a worker's ``stored_transcript_target``).
    """
    store = authority_persistence(authority)
    target = transcript_target(authority, ref) if target is None else target
    rows = prepared[1] if prepared is not None and prepared[0] == target else prepared_rows(store, target)
    read_live, display, truncated = rows.live, rows.display, rows.truncated
    if rows.fingerprint is not None and _fingerprint(store, target) == rows.fingerprint:
        # Nothing a read would see moved since the rows were read: reuse the cached merged tuple.
        cached = merged_prepared_history(rows)
        return cached if as_tuple else list(cached)
    live = _live_rows(store, target)
    live_ids = {row['_row_id'] for row in live}
    if not read_live <= live_ids:
        rows = prepared_rows(store, target)
        read_live, display, truncated = rows.live, rows.display, rows.truncated
        live = _live_rows(store, target)
    elif live_ids - read_live:
        # Rows appended since the prepare count against the archive budget too (no lineage re-read).
        display, cut = _fit_archive(live, display)
        truncated = truncated or cut
    out = [{**{k: v for k, v in row.items() if k != '_row_id'}, 'row_id': row['_row_id']}
           for row in _merge_live_in_stored_order(display, live)]
    if truncated and out:
        out[0]['archived_truncated'] = True  # earlier archived history was left out (the byte budget)
    return tuple(out) if as_tuple else out


def reopen_local_session(authority, ref):
    """The first admitted turn makes a finalized local session live again (#85303).

    Mounting (``session.resume``) is a read and leaves ``ended_at``/``end_reason`` alone; the drain
    calls this after the turn's local preflight, before execution routes it. A TUI shutdown / WS
    disconnect / idle eviction stamps ``end_reason`` on the physical row. ``SessionStore`` reads any
    stamped row as a stale route (#54878) and, since those reasons are not recoverable, answers the
    turn with a FRESH session — the client keeps waiting on an id that never emits again. The classic
    surfaces clear the stamp on the first real turn (tui_gateway ``_reopen_if_finalized``); the
    authority must too. Only the lineage tip is reopened: a
    compression parent or reset predecessor is never the physical target.
    """
    live = authority.sessions.get(ref.session_id)
    if live is None or live.source is None or live.source.platform != Platform.LOCAL:
        return
    store = authority_persistence(authority)
    target = store.bindings.receipt(ref.session_id).current_target
    row = store.sessions.get(target)
    if row is not None and row.end_reason is not None:
        store.sessions.reopen(target)


def reset_local_session(store, old_entry, session_id, now, display_name):
    entry = SessionEntry(old_entry.session_key, session_id, now, now,
        origin=old_entry.origin, platform=old_entry.platform, chat_type=old_entry.chat_type,
        display_name=display_name if display_name is not None else old_entry.display_name,
        is_fresh_reset=True)
    handle = store._persistence_for_key(old_entry.session_key)
    epochs = getattr(store, '_local_authority_epochs', None) or {}
    epoch = (epochs.get(handle.scope.hermes_home_key, store._local_authority_epoch) if handle is not None
             else store._local_authority_epoch)
    handle.bindings.reset_target(epoch=epoch, parent_session_id=old_entry.session_id, entry=entry.to_dict())
    with store._lock:
        current = store._entries.get(old_entry.session_key)
        # A route dropped or moved while the reset committed stays as that later change left it.
        if current is None or current.session_id != old_entry.session_id:
            return None
        _publish_local_route_locked(store, entry)
    return entry


def restore_completion_route(runner, session_key):
    """Background work that outlived its local session reports after a restart: boot left that ended
    session unrestored, so restore it first, as ``authorize`` does on a viewer's first touch, and its
    completion is noted on it as before. Anything else is left to the delivery's own checks."""
    from gateway.run import _parse_session_key
    from gateway.session_authorities import active_authority
    authority, parsed = active_authority(runner), _parse_session_key(session_key) or {}
    if authority is None or parsed.get('platform') != Platform.LOCAL.value or parsed['chat_id'] in authority.sessions:
        return
    with contextlib.suppress(AuthorityRefusal):
        restore_local_session(authority, parsed['chat_id'])


def _messaging_lanes():
    """Every source label ``_messaging_platform`` names a messaging lane for: the platform values and the
    bundled (by directory and manifest name) and registered plugin platforms."""
    from gateway.platform_registry import platform_registry
    from gateway.session_route_recovery import _messaging_platform
    names, aliases = Platform._scan_bundled_plugin_platforms()
    labels = {platform.value for platform in Platform} | names | set(aliases) | platform_registry.registered_names()
    return frozenset(label for label in labels if _messaging_platform(label) is not None)


async def release_handed_off_receipts(store, *, epoch):
    """Boot heal for #143286: an older build's ``/handoff`` (or a platform ``/resume``) moved a local
    session onto a messaging lane but kept its local receipt, so every open, pin or rename refused it
    (``stored identity mismatch``) and its title never resolved. Retire each such receipt, so the row
    restores from its route like any other platform session, and move the rest of its conversation
    there with it. Only receipts whose CURRENT target a messaging lane now holds: any other refused
    receipt stays as it is, logged when it is touched. *store* is the storage interface handle.
    The lane names come from a plugin manifest scan (file reads): resolved on asyncio.to_thread, so only the
    bindings write runs on the store's own pool."""
    lanes = await asyncio.to_thread(_messaging_lanes)
    handed = await store.aio.bindings.release_handed_off_receipts(epoch=epoch, lanes=lanes)
    for owner, (target, source) in handed.items():
        logging.getLogger(__name__).info(
            'Local session %s was handed off to %s (row %s); released its local receipt', owner, source, target)


def local_receipt_ids(authority):
    """The receipts boot restores: an open row (or one compressed away, for its catch-up), unsettled input
    or a stored close. An ended session keeps its receipt and stays resumable; ``authorize`` restores it
    on first touch, so the live registry no longer grows with every session ever opened (#143547 LC-36)."""
    return authority_persistence(authority).bindings.boot_session_ids()


def recover_local_sessions(authority, *, schedule=False):
    from gateway.session_viewer_close import forget_finished_closes
    forget_finished_closes(authority)
    orphans = []
    for sid in local_receipt_ids(authority):
        try:
            ref = restore_local_session(authority, sid)
            pending = authority_persistence(authority).admissions.list(session_id=sid)
            if any(row.status == 'unknown' for row in pending):
                continue  # the drain pauses on it until its user's Discard
            if schedule and pending:
                authority._schedule(ref)
            orphans.append(sid)
        except (_ReceiptRefused, _CatchUpPending):
            continue  # logged: the check that refused it, or the catch-up handed to a worker
        except AuthorityRefusal as exc:
            logging.getLogger(__name__).warning('Local session %s paused: %s', sid, _refused_check(exc))
    if schedule:
        # A last-viewer close the previous owner stopped before completing (#134889 LC-6b).
        from gateway.session_viewer_close import rearm_persisted_closes, resume_stored_close
        for sid in rearm_persisted_closes(authority):
            resume_stored_close(authority, sid, authority_persistence(authority).admissions.list(session_id=sid))
        from gateway.session_viewer_close import arm_startup_orphan_closes
        arm_startup_orphan_closes(authority, orphans)
