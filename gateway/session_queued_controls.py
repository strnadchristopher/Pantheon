"""Steer and Edit of a still-queued admission: ``prompt.steer_queued`` / ``prompt.replace_queued``.

Both consume the queued row inside one owner write transaction, so it can never also run as its own
queued turn, and a retry replays the recorded outcome. There is no reorder verb: one FIFO per session.

A steer is a TRANSFER to the running claim, not an outcome: the row goes queued -> terminal
``steering`` bound to the claim's generation, and settles with that claim (``steered`` once the claim
completes with the text delivered, ``interrupted`` otherwise; queued again in its own FIFO place when
the text never reached the claim's agent, or its owner was killed and no saved steer row names it).
The fence is ``authority.steer_transfers``, changed only
under the session's ``event_stream.lock`` (the lock the drain clears ``executing`` under): no storage
write ever waits under that lock, which loop-side receipts, attaches and publication take.
"""
import asyncio
import contextlib
import re
from dataclasses import asdict, dataclass
from functools import partial

from gateway.session_contract import SessionRef
from gateway.session_persistence import authority_persistence
from persistence.authority.admissions import QueuedReplacement, steer_replayed
from persistence.authority.vocabulary import STEERING
from persistence.core.errors import AuthorityRefusal

# A steer carries plain text, its presentation and its pictures. Other attachments, finite runs, classic-CLI
# turns, native envelopes and automation rows are whole turns: neither verb may drop what they carry.
_TEXT_ONLY = frozenset({'text', 'surface_v1', 'display_v1', 'local_operator_v1', 'audience_v1'})
# Sessions launched from an interactive local surface (classic CLI, TUI, Desktop, ACP editor): their
# plain-text rows are prompt.submit input, whose observers settle a ``steered``/``cancelled`` row.
# Their rows are stored as ``local`` from the first turn on (``session_policy.STORED_AS_LOCAL``: no other label is).
# ``desktop`` is the label a Desktop chat migrated from main keeps (hermes_state_local_migration).
# cron, kanban, a2a and hosted-room (bot_room) producers read a saved result for every outcome they
# do not name, so a transfer or replacement would strand them: never offered, refused by name.
INTERACTIVE_SOURCES = frozenset({'cli', 'tui', 'gui', 'desktop', 'acp', 'local'})
_UNREAD = object()


def handlers(connection):
    from gateway.session_queue_hold import resume_queue
    return {'prompt.steer_queued': partial(steer_queued, connection),
            'prompt.replace_queued': partial(replace_queued, connection),
            'prompt.resume_queue': partial(resume_queue, connection)}


def _interactive(authority, session_id):
    """The session's frozen launch source (a local session's row records it) names a local surface.
    One plain read per session, cached (``get_session`` flushes token counts, a write), done by the
    readers of ``read_then_lock`` outside the stream lock. Read into a local: a retirement may drop the
    cached entry meanwhile."""
    sources = authority.launch_sources
    source = sources.get(session_id, _UNREAD)
    if source is _UNREAD:
        found = authority_persistence(authority).sessions.list_row(session_id)
        if found is None:
            return False
        source = sources[session_id] = found.source
    return source in INTERACTIVE_SOURCES


def _pictures_only(payload):
    """A row's attachments can join a running turn: a model reads a picture there, not audio or video."""
    return all(mime.startswith('image/') for mime in (payload.get('attachments_v1') or {}).get('media_types', ()))


def queued_controls(authority, row):
    """The queued-row verbs this owner serves for ``row``: a client shows only these (an older owner
    lists none, so its clients show none)."""
    payload = row.get('payload') or {}
    text = payload.get('text')
    extra = set(payload) - _TEXT_ONLY
    if (row.get('status') != 'queued' or extra - {'attachments_v1'} or not isinstance(text, str) or not text.strip()
            or (payload.get('display_v1') or {}).get('kind') == 'hidden' or not _pictures_only(payload)
            or not _interactive(authority, row['target_session_id'])):
        return []
    return ['steer'] if extra else ['steer', 'replace']


def pending_rows(authority, ref):
    """The pending rows a viewer is shown, plus each queued admission in transfer to the running
    claim: listed ``started`` and ``steering``, because it may still go back to its queue place, and a
    client must not retire an admission it no longer sees. Callers do NOT hold the stream lock:
    transfer IDs are snapshotted under a brief lock, then all storage reads run outside it."""
    from gateway.session_authority import admission_row
    rows = {row['admission_id']: row for row in authority._pending_rows(ref)
            if (row['payload'].get('local_automation_v1') or {}).get('home_result') is not True}
    live = authority.sessions.get(ref.session_id)
    if live is not None:
        with live.event_stream.lock:
            entry = authority.steer_transfers.get(ref.session_id)
            transfer_ids = tuple(entry[1]) if entry is not None else ()
    else:
        entry = authority.steer_transfers.get(ref.session_id)
        transfer_ids = tuple(entry[1]) if entry is not None else ()
    for admission_id in transfer_ids:
        row = authority_persistence(authority).admissions.get(admission_id=admission_id)
        if row is not None and row.status == 'terminal' and row.outcome == STEERING:
            rows[admission_id] = admission_row(row)
    return sorted(rows.values(), key=lambda row: row['seq'])


async def _queued(connection, ref, admission_id):
    from gateway.session_authority import admission_row
    receipt = await connection.authority.receipt(connection.actor, ref, admission_id)
    return receipt, admission_row(authority_persistence(connection.authority).admissions.get(admission_id=admission_id))


def steer_transfers(authority, session_id, generation):
    """``{admission_id: delivered}`` handed to this claim; the caller holds the stream lock. Read by
    the claim's settlement after its execution returned, when no transfer can still be delivered.
    The agent settles each one by its ticket (the admission id), never by its text: one no drain of
    the turn consumed (still buffered, or dropped unread) reads undelivered and goes back to its queue."""
    entry = authority.steer_transfers.get(session_id)
    if entry is None or entry[0] != generation:
        return None
    adopted_generation, agent = authority.adopted.get(session_id, (None, None))
    withdraw = getattr(agent, 'withdraw_steer', None) if adopted_generation == generation else None
    for admission_id, delivered in entry[1].items():
        if delivered and callable(withdraw) and withdraw(admission_id):
            entry[1][admission_id] = False
    return dict(entry[1])


def _register(authority, session_id, generation, admission_id):
    """``{admission_id: delivered}`` for the claim ``generation``."""
    entry = authority.steer_transfers.get(session_id)
    if entry is None or entry[0] != generation:
        entry = authority.steer_transfers[session_id] = (generation, {})
    entry[1].setdefault(admission_id, False)  # a concurrent duplicate never resets a delivery


def _unregister(authority, session_id, generation, admission_id):
    entry = authority.steer_transfers.get(session_id)
    if entry is not None and entry[0] == generation and entry[1].get(admission_id) is False:
        del entry[1][admission_id]


def _receiving_agent(authority, session_id, generation):
    """The agent the running claim adopted, while that claim still executes and has not returned
    (``_execution_returned``: its finished agent would carry the text into the next turn). None
    before adoption (a latched text would be dropped if construction then failed), once the claim
    failed or was cancelled (``executing`` cleared, no result: its settlement may already have read
    the transfers, stranding the row at ``steering``), and for a turn with no steer seam."""
    adopted_generation, agent = authority.adopted.get(session_id, (None, None))
    if (adopted_generation != generation
            or authority.executing.get(session_id) != generation
            or authority._execution_returned(SessionRef(authority.profile_id, session_id), generation)
            or not callable(getattr(agent, 'steer', None))):
        return None
    return agent


def _voice(row):
    """The mode a steer was said aloud in (its committed ``voice_aside``), None when typed."""
    return (((row.get('payload') or {}).get('surface_v1') or {}).get('voice_aside') or {}).get('mode')


async def _pictures(row):
    """The row's committed pictures as verified local paths. One that no longer verifies refuses the steer, so
    the row stays queued and its own turn reports it."""
    media = (row['payload'].get('attachments_v1') or {}).get('media')
    if not media:
        return ()
    from gateway.session_ingress_media import restore_native_media
    try:
        return tuple(await asyncio.to_thread(restore_native_media, media))
    except (OSError, ValueError) as exc:
        raise AuthorityRefusal('steer_unavailable', field='admission_id', detail='a picture could not be read') from exc


def _deliver(authority, session_id, generation, agent, row, images, person):
    """Hand the committed text and pictures to the claim's agent; the caller holds the stream lock. False once
    the claim stopped executing (its settlement then decides the row) or its agent refused them. A *person*'s
    message also moves the turn's foreground terminal command to the background, so it is read now."""
    admission_id, text, voice = row['admission_id'], row['payload']['text'], _voice(row)
    entry = authority.steer_transfers.get(session_id)
    if (entry is None or entry[0] != generation or admission_id not in entry[1]
            or _receiving_agent(authority, session_id, generation) is not agent):
        return False
    if not entry[1][admission_id]:
        # Ticketed by its admission id: settlement withdraws exactly it if no drain of the turn consumed it.
        ticketed = callable(getattr(agent, 'withdraw_steer', None))
        extra = {**({'voice': voice} if voice else {}), **({'images': images} if images else {})}
        entry[1][admission_id] = bool(agent.steer(text, ticket=admission_id, submission_id=row['request_id'], **extra) if ticketed
                                      else agent.steer(text, **extra))
        if person and entry[1][admission_id]:
            yield_foreground(agent)
    return entry[1][admission_id]


def yield_foreground(agent):
    """A person's message reached *agent*'s turn: a terminal command it waits on continues in the background."""
    if callable(release := getattr(agent, 'yield_foreground_commands', None)):
        release()


def _miss(authority, session_id, admission_id):
    """Remember a person's message its turn did not take, so no later one passes it (``join_running``)."""
    missed = authority.__dict__.setdefault('missed_turn', {}).setdefault(session_id, [])
    if admission_id not in missed:
        missed.append(admission_id)


async def still_missed(authority, session_id):
    """Whether a message noted by ``_miss`` is still queued. One that has started its own turn since is forgotten."""
    missed = authority.__dict__.setdefault('missed_turn', {})
    if not (waiting := tuple(missed.get(session_id, ()))):
        return False
    rows = await asyncio.to_thread(lambda: [authority_persistence(authority).admissions.get(admission_id=key) for key in waiting])
    queued = {row.admission_id for row in rows if row is not None and row.status == 'queued'}
    missed[session_id] = [key for key in missed.get(session_id, ()) if key in queued or key not in waiting]
    if not missed[session_id]:
        del missed[session_id]
        return False
    return True


async def _behind_missed(authority, session_id, admission_id, generation):
    """Whether an earlier message no turn took is still queued; this one then waits behind it. One that still waits
    for the agent of a turn before *generation* missed it: that turn is over."""
    for (waiting_session, other), (ids, _) in authority.__dict__.get('steers_awaiting_agent', {}).items():
        if waiting_session == session_id and other < generation:
            for key, by_person in ids:
                if by_person and key != admission_id:
                    _miss(authority, session_id, key)
    if not await still_missed(authority, session_id):
        return False
    _miss(authority, session_id, admission_id)
    return True


async def _room_for(authority, ref, generation, images):
    """Refuse pictures that would take the running turn past what one request may hold: nothing later removes them."""
    if not images:
        return
    from agent.image_eviction_policy import OUTBOUND_IMAGE_LIMIT
    from gateway.session_ingress_media import wire_attachments
    rows = await asyncio.to_thread(pending_rows, authority, ref)
    held = sum(str(item['mime']).startswith('image/') for row in rows
               if row['generation'] == generation and row['status'] != 'queued' for item in wire_attachments(row['payload']))
    if held + len(images) > OUTBOUND_IMAGE_LIMIT:
        raise AuthorityRefusal('steer_unavailable', field='admission_id', detail='the running turn holds too many pictures')


def steer_own(connection, ref, admission_id, generation=None, *, person):
    """Hand over the row a send just admitted. Its sender asked for exactly this, so the launch-source rule
    for other producers' rows does not apply."""
    return steer_queued(connection, ref, {'admission_id': admission_id}, own=True, person=person, only=generation)


def steer_when_adopted(connection, ref, admission_id, generation, *, person):
    """A steer sent before the running claim built its agent stays queued and joins that turn once the
    agent exists, in the order sent. When the claim ends first, the queue runs it as the next turn."""
    authority, session_id = connection.authority, ref.session_id
    waiting = authority.__dict__.setdefault('steers_awaiting_agent', {})

    def building():
        return (authority.executing.get(session_id) == generation
                and session_id not in getattr(authority, '_managed_workers', {})
                and authority.adopted.get(session_id, (None, None))[0] != generation)

    if (session_id, generation) in waiting:
        ids = waiting[session_id, generation][0]
        if (admission_id, person) not in ids:
            ids.append((admission_id, person))
        return
    if not building():
        return

    async def deliver(ids):
        try:
            while building():
                await asyncio.sleep(0.1)
            while ids:
                key, by_person = ids[0]
                try:
                    if not (by_person and await _behind_missed(authority, session_id, key, generation)):
                        await steer_own(connection, ref, key, generation, person=by_person)
                except AuthorityRefusal:
                    if by_person:
                        _miss(authority, session_id, key)
                ids.pop(0)
        finally:
            waiting.pop((session_id, generation), None)

    ids = [(admission_id, person)]
    waiting[session_id, generation] = (ids, asyncio.create_task(deliver(ids)))


# A prompt with any of these is a whole turn of its own: a launched or finite run, a live voice exchange, a
# hidden or Conclave input, a turn with its own model or sender.
_OWN_TURN = ('queued', 'finite', 'unattended', 'hermes_launched', 'surface', 'voice_context', 'interrupted', 'voice_turn',
             'turn_author', 'api_text', 'model_override', 'clarify_batch')
_COMMAND = re.compile(r'\s*/[\w-]+(\s|$)')


def joins_running(params):
    """Whether a ``prompt.submit`` is a message the running turn can read, not one that asked to wait
    (``queued``) or needs its own turn."""
    text = params.get('text')
    return (isinstance(text, str) and not any(params.get(key) for key in _OWN_TURN)
            and params.get('audience') != 'conclave'
            and params.get('display_kind') != 'hidden' and _COMMAND.match(text) is None)


async def join_running(connection, ref, admission_id, status, generation=None, *, person):
    """Hand a row just admitted to the running turn (only *generation*, when named); whether that turn has it.
    One the turn cannot take stays queued and runs next, and so does every later one until it has started."""
    authority = connection.authority
    handle = authority._handle(ref) if status == 'queued' else None
    if person and handle is not None and await _behind_missed(authority, ref.session_id, admission_id,
                                                              handle.execution_generation):
        return False
    if handle is not None and handle.execution_state == 'running' and generation in (None, handle.execution_generation):
        running = handle.execution_generation
        if (ref.session_id, running) in authority.__dict__.get('steers_awaiting_agent', {}):
            steer_when_adopted(connection, ref, admission_id, running, person=person)  # behind the ones sent before it
        else:
            try:
                await steer_own(connection, ref, admission_id, generation, person=person)
            except AuthorityRefusal:
                steer_when_adopted(connection, ref, admission_id, running, person=person)
                if person and (ref.session_id, running) not in authority.__dict__.get('steers_awaiting_agent', {}):
                    _miss(authority, ref.session_id, admission_id)
    elif person and handle is not None:
        _miss(authority, ref.session_id, admission_id)
    row = await asyncio.to_thread(authority_persistence(authority).admissions.get, admission_id=admission_id)
    return row is not None and steer_replayed(row)


@dataclass(frozen=True)
class _Coordinator:
    """What the steer verbs read of a connection."""
    authority: object
    actor: object


async def send_or_steer(authority, actor, request, generation):
    """Admit *request* and hand it to the running turn *generation* (None: it is the next turn). The admission is the
    only record of it, so an exact repeat, also after a restart, finds what became of the words: read by that turn, or
    still queued. Returns ``sent_status``."""
    receipt = await authority.submit(actor, request, resumes_hold=True)
    if generation is None:
        return receipt.status
    steered = await join_running(_Coordinator(authority, actor), request.ref, receipt.admission_id, receipt.status, generation,
                                 person=False)
    return 'queued' if steered else receipt.status


def sent_status(row):
    """What the sender of an admission is told: one a running turn took reads as accepted, never as that turn's end."""
    return 'queued' if steer_replayed(row) else row.status


async def steer_queued(connection, ref, params, *, own=False, person=True, only=None):
    """``prompt.steer_queued``: hand a queued row to the running turn (*only*: that generation, or it stays queued).
    One at a time per chat, so two never both take the turn's last room for pictures."""
    live = connection.authority.sessions.get(ref.session_id)
    async with live.steer_lock if live is not None else contextlib.nullcontext():
        return await _steer_queued(connection, ref, params, own=own, person=person, only=only)


async def _steer_queued(connection, ref, params, *, own, person, only):
    authority, admission_id = connection.authority, params['admission_id']
    authority.authorize(connection.actor, ref, 'session:control')
    receipt, row = await _queued(connection, ref, admission_id)
    if steer_replayed(row):
        if row['outcome'] == STEERING:
            # A transfer committed under an uncertain failure is still fenced to its claim: deliver it.
            images = await _pictures(row)
            with authority.sessions[ref.session_id].event_stream.lock:
                agent = _receiving_agent(authority, ref.session_id, row['generation'])
                if agent is not None:
                    _deliver(authority, ref.session_id, row['generation'], agent, row, images, person)
            authority._publish_pending(ref)  # the failed first try may not have told any client it joined
        return asdict(receipt)  # an exact retry replays the committed transfer
    if receipt.status != 'queued':
        raise AuthorityRefusal('admission_started')
    if not _pictures_only(row['payload']) or not own and 'steer' not in queued_controls(authority, row):
        raise AuthorityRefusal('unsupported_control')
    handle = authority._handle(ref)
    if handle.execution_state != 'running' or only not in (None, handle.execution_generation):
        raise AuthorityRefusal('session_idle')
    generation, live = handle.execution_generation, authority.sessions[ref.session_id]
    images = await _pictures(row)
    await _room_for(authority, ref, generation, images)
    session_id = ref.session_id
    with live.event_stream.lock:
        agent = _receiving_agent(authority, session_id, generation)
        if agent is None:
            # Refused before the row is touched: it stays queued and runs in FIFO order.
            raise AuthorityRefusal('steer_unavailable', field='admission_id',
                                   detail='the running turn has no agent to take a steer yet')
        _register(authority, session_id, generation, admission_id)
    from gateway.session_authority import admission_row
    from gateway.session_runtime_workers import tracked_write
    admissions = authority_persistence(authority).admissions
    try:
        # The storage wait runs with no lock held; the registration above is the claim's fence.
        committed, fresh = await tracked_write(authority, partial(
            admissions.steer, epoch=authority.epoch, admission_id=admission_id, generation=generation))
    except AuthorityRefusal:
        # A definite refusal: nothing committed. Any other failure may follow a commit, so the fence
        # stays and the claim's settlement decides the row (a no-op when nothing committed).
        with live.event_stream.lock:
            _unregister(authority, session_id, generation, admission_id)
        raise
    if fresh:
        with live.event_stream.lock:
            delivered = _deliver(authority, session_id, generation, agent, row, images, person)
        if not delivered:
            # The claim ended first: the text reached nobody, so the admission is queued again.
            await tracked_write(authority, partial(admissions.revert_steer, epoch=authority.epoch,
                                                   admission_id=admission_id, generation=generation))
            with live.event_stream.lock:
                _unregister(authority, session_id, generation, admission_id)
            authority._publish_pending(ref)
            authority._schedule(ref)
            raise AuthorityRefusal('steer_unavailable', field='admission_id',
                                   detail='the running turn ended before the steer reached it')
        from gateway.session_busy_controls import person_input_joined
        person_input_joined(authority, ref)
        authority._publish_pending(ref)  # the card leaves the queue: its text is in the running turn
    return asdict(authority._receipt(admission_row(committed)))


def publish_transfers(authority, ref, generation):
    """After the claim's settlement: each admission it carried publishes the outcome it settled to
    (``steered``, or ``cancelled`` for an interrupted transfer, as a turn's completion reports it)."""
    live = authority.sessions.get(ref.session_id)
    entry = authority.steer_transfers.get(ref.session_id)
    if live is None or entry is None or entry[0] != generation:
        return
    with live.event_stream.lock:
        authority.steer_transfers.pop(ref.session_id, None)
    for admission_id in entry[1]:
        row = authority_persistence(authority).admissions.get(admission_id=admission_id)
        if row is not None and row.status == 'terminal' and row.outcome in ('steered', 'interrupted'):
            authority._settle_cancelled(ref, admission_id,
                                        outcome='steered' if row.outcome == 'steered' else 'cancelled')
        elif row is not None and row.status == 'queued' and not (row.payload.get('display_v1') or {}).get('kind'):
            _miss(authority, ref.session_id, admission_id)  # unread: it still comes before what is sent from now on
    authority._publish_pending(ref)  # an undelivered transfer is queued again


async def replace_queued(connection, ref, params):
    """Cancel the queued admission and admit the edit at the FIFO tail under a new identity, in one
    write. The replacement is bound to the admission it retired: an exact retry (same old admission,
    same new ``submission_id``) answers the same new admission; any other old admission under that
    ``submission_id`` is ``admission_conflict``, decided inside the admission's own transaction."""
    authority, actor, old_id = connection.authority, connection.actor, params['admission_id']
    # Editing a text-only queued prompt must not sweep in or consume unrelated composer-staged images.
    request = connection.submission(
        ref,
        {key: value for key, value in params.items() if key != 'admission_id'},
        use_staged_images=False,
    )
    receipt, row = await _queued(connection, ref, old_id)
    store = authority_persistence(authority)
    replacement = await asyncio.to_thread(store.admissions.find, principal_id=actor.subject,
                                          session_id=ref.session_id, request_id=request.request_id)
    if replacement is None:
        if receipt.status != 'queued':
            raise AuthorityRefusal('admission_started')
        if 'replace' not in queued_controls(authority, row):
            raise AuthorityRefusal('unsupported_control')
        authority.cancel_obligations.add(old_id)  # owed from before the write, like prompt.cancel
        from gateway.session_queue_hold import inherit
        inherit(authority, ref, row['request_id'], request.request_id)  # an edit of a held row stays held
    elif (receipt.status, receipt.outcome) != ('terminal', 'cancelled'):
        raise AuthorityRefusal('admission_conflict')  # that request id names other work
    try:
        admitted = await authority.submit(actor, request, queue_while_restarting=connection._operator is True,
                                          replaces=QueuedReplacement(old_id), home_dispatch=True)
    finally:
        old = store.admissions.get(admission_id=old_id)
        if old_id in authority.cancel_obligations and (old.status, old.outcome) == ('terminal', 'cancelled'):
            authority._settle_cancelled(ref, old_id)
        elif old.status == 'queued':
            authority.cancel_obligations.discard(old_id)  # refused: nothing committed
    from gateway.session_ingress_media import release_admission_media
    await asyncio.to_thread(release_admission_media, store, old_id)
    return asdict(admitted)
