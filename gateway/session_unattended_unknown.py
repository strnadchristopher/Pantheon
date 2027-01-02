"""An ``unknown`` turn that settles itself as interrupted (#134889 GW-10, #139532, #164405).

A turn lost across an owner restart is fenced ``unknown``: it is never replayed, because its side
effects are unknown. A person's fresh input (or Discard) closes it. An automation delivery has
nobody to ask: a cron run (``CRON_PRINCIPAL_ID``),
a process completion or heartbeat (``automation:<route>``, ``local_automation_v1``, a native
envelope's ``automation`` block) or a webhook delivery (``webhook_delivery``) or a Kanban card
attempt (``kanban_card_v1``, set by the dispatcher). Pausing on it stalls every message queued
behind it until an operator notices (a Bot Chat sat ten hours behind one).

A person's own chat message (a native messaging envelope: Telegram, Discord, Slack, WeChat, ...)
settles the same way, and that chat is told in place that the turn was stopped and not re-run. A
paused FIFO there only looked dead: every later message was saved and never answered until the
person wrote again (#164405, #166028). The person keeps the decision the fence protected: nothing
re-runs, and they can send the request again.

A Desktop, TUI or CLI message lost in a restart settles at boot (``settle_lost_local``), after the turns that
can safely resume were taken out: its transcript says which message was lost. API turns keep the pause, and so
does a local turn fenced while this owner runs.

Such a row settles through the same fenced resolution a person's Discard uses
(``admissions.resolve_unknown``): terminal ``interrupted``, never requeued or replayed, with a
Hermes transcript notice committed in the same transaction. No second recovery store.
"""
from __future__ import annotations

import logging
from functools import partial

from persistence.authority.vocabulary import CRON_PRINCIPAL_ID

logger = logging.getLogger(__name__)

LOST_TURN_NOTICE = ('This turn was interrupted when Hermes restarted. '
                    'Some actions may already have run. Check before resending.')


def is_unattended(row) -> bool:
    """True for an admission no person submitted (so nobody can be asked to resend it)."""
    principal = row.get('principal_id') or ''
    if principal == CRON_PRINCIPAL_ID or principal.startswith('automation:'):
        return True
    payload = row.get('payload') or {}
    native = payload.get('native_text_v1') or {}
    # A webhook delivery: the provider already got its 202 and nobody can be asked to resend it.
    # A Kanban card attempt (#134889 KB-8): the dispatcher's marker, committed only by
    # ``SessionAuthority.submit(_kanban_card=...)``; a card row main minted without it still pauses.
    return ('local_automation_v1' in payload or 'kanban_card_v1' in payload
            or 'automation' in native or 'webhook_delivery' in native)


def is_chat_message(row) -> bool:
    """True for a person's message a messaging adapter admitted (a native envelope, not a hosted
    room's dispatch): its chat can be told the turn was lost, so it never needs to pause."""
    payload = row.get('payload') or {}
    return 'native_text_v1' in payload and not str(row.get('request_id') or '').startswith('hosted:')


def _settles_itself(row) -> bool:
    return is_unattended(row) or is_chat_message(row)


def _notice(row):
    from agent.turn_failure_copy import AUTOMATION_INTERRUPTED_NOTICE, LOST_CHAT_TURN_NOTICE
    return AUTOMATION_INTERRUPTED_NOTICE if is_unattended(row) else LOST_CHAT_TURN_NOTICE


def _self_settling_unknown(records):
    """``(row, notice)`` per lost admission that settles itself."""
    from gateway.session_authority import admission_row
    # Pantheon resolves each admission on its own (``resolve_unknown`` settles one row), so each
    # lost row is judged by itself: a Desktop/TUI/API row still pauses its FIFO.
    return [(row, _notice(row)) for row in map(admission_row, records)
            if row['status'] == 'unknown' and _settles_itself(row)]


def settle_recovered_unattended(store, epoch) -> int:
    """Boot recovery, right after ``admissions.recover`` fenced lost turns ``unknown`` and before
    any FIFO is scheduled: settle every unattended one. A chat message settles later, in its drain
    or ``recover_native_sessions``, once its adapter is connected to tell the chat
    (``settle_unattended_unknown``). Synchronous; runs off the owner loop. *store* is the profile's
    storage interface handle."""
    from agent.turn_failure_copy import AUTOMATION_INTERRUPTED_NOTICE
    from gateway.session_ingress_media import release_admission_media
    from persistence.core.errors import AuthorityRefusal
    from gateway import force_update
    from gateway.session_restart_resume import is_chat_wake
    found = _self_settling_unknown(store.admissions.list_unknown())
    # A forced update continues a chat's wake-up turn too: ``recover_lost_at_boot`` decides that row.
    forced = force_update.running() is not None
    unattended = [row for row, notice in found
                  if notice == AUTOMATION_INTERRUPTED_NOTICE and not (forced and is_chat_wake(row))]
    settled = 0
    for row in unattended:
        try:
            store.admissions.resolve_unknown(epoch=epoch, admission_id=row['admission_id'],
                                             generation=row['generation'],
                                             **_closing(store, row, AUTOMATION_INTERRUPTED_NOTICE))
        except AuthorityRefusal as exc:
            logger.warning('Lost automation admission %s left unknown: %s', row['admission_id'], exc.reason)
            continue
        release_admission_media(store, row['admission_id'])
        settled += 1
        logger.info('Lost automation admission %s on session %s settled interrupted (not replayed)',
                    row['admission_id'], row['target_session_id'])
    return settled


def _answer_saved(store, session_id) -> bool:
    """Whether a lost turn saved its final answer: the transcript ends with it, not with a reply that a stop gate
    (``agent/turn_stop_gates.py``) or a cut-off sent back to work. Every message it read is stored before that."""
    from persistence.conversation.messages import TranscriptRead
    from persistence.core.errors import PersistenceError
    segment = store.lineage.current_segments([session_id]).get(session_id, session_id)
    try:
        read = store.messages.read_transcript(segment, TranscriptRead(limit=64, latest=True))
    except PersistenceError:  # one damaged chat must not keep the gateway from starting
        logger.warning('Could not read whether the lost turn of session %s was answered', session_id, exc_info=True)
        return False
    rows = [row for row in read if row.role not in ('session_meta', 'system')]
    last = rows[-1] if rows else None
    return (last is not None and last.role == 'assistant' and not last.tool_calls and not last.display_kind
            and last.finish_reason in (None, '', 'stop') and bool(str(last.content or '').strip()))


def _lost_message(store, row) -> dict:
    """What a client needs to offer the lost work of *row* again: the ids of its message, the full text and the
    pictures of that message and of every one that joined the turn (each saved as read, so never run again). Empty
    when no person's unanswered message was in it. A continuation's own text is a hidden note, so the message it continued
    stands for it. The pictures stay on disk for the media sweep's 24 hours from now; ``attachments_lost`` says
    that some are already gone."""
    from gateway.session_assist import without_project_block
    from gateway.session_authority import admission_row
    from gateway.session_ingress_media import RETRY_ATTACHMENT_LIMIT, keep_attachments, wire_attachments
    from gateway.session_restart_resume import PAYLOAD_KEY, marker, submission_id
    from gateway.session_display import AGENT_MESSAGE
    from persistence.authority.admissions import steer_replayed

    def unseen(message):  # not words the person sent: hidden, or another agent's
        return (message['payload'].get('display_v1') or {}).get('kind') in ('hidden', AGENT_MESSAGE)

    turns = [row]
    while (earlier := marker(turns[-1]['payload']).get('of')) and (record := store.admissions.get(admission_id=earlier)):
        turns.append(admission_row(record))
    claims, original = {(turn['owner_epoch'], turn['generation']) for turn in turns}, turns[-1]
    said = (original['payload'].get(PAYLOAD_KEY) or {}).get('text') or ('' if unseen(original) else original['payload'].get('text'))
    messages = [] if _settles_itself(original) or (unseen(original) and not said) else [(original, said or '')]
    own, answered = {turn['admission_id'] for turn in turns}, _answer_saved(store, row['target_session_id'])
    # A turn stopped by a restart settles what it had read ``interrupted``, under its own claim.
    messages += [(joined, joined['payload'].get('text') or '') for joined in map(
        admission_row, store.admissions.list(session_id=row['target_session_id'], pending_only=False))
        if (steer_replayed(joined) or joined['outcome'] == 'interrupted') and joined['admission_id'] not in own and not answered
        and (joined['owner_epoch'], joined['generation']) in claims and not unseen(joined) and not is_unattended(joined)]
    if not messages:
        return {}
    found = {'admission_id': messages[0][0]['admission_id'], 'submission_id': submission_id(messages[0][0]),
             'text': '\n\n'.join(filter(None, (without_project_block(text) for _, text in messages)))}
    sent = [item for message, _ in messages for item in wire_attachments(message['payload'])]
    kept = [item for message, _ in messages for item in keep_attachments(message['payload'])][:RETRY_ATTACHMENT_LIMIT]
    return {**found, **({'attachments': kept} if kept else {}), **({'attachments_lost': True} if len(kept) < len(sent) else {})}


def _closing(store, row, notice) -> dict:
    """The transcript notice of a self-settling turn: *notice*, or the person's messages that had joined it."""
    from agent.turn_failure_copy import lost_message_notice
    lost = _lost_message(store, row)
    return {'notice': lost_message_notice(lost['text']), 'display_metadata': lost} if lost else {'notice': notice}


def settle_lost_local(store, epoch) -> int:
    """Boot recovery, once ``recover_lost_at_boot`` has kept the turns whose actions may have run ``unknown``: close
    each one a person sent from a local surface, quoting their message, so what they queued behind it runs.
    Nothing re-runs. Synchronous; runs off the owner loop."""
    from gateway.session_authority import admission_row
    from gateway.session_queued_controls import INTERACTIVE_SOURCES
    from persistence.core.errors import AuthorityRefusal
    settled = 0
    for row in map(admission_row, store.admissions.list_unknown()):
        if _settles_itself(row) or str(row.get('request_id') or '').startswith('hosted:'):
            continue
        session = store.sessions.get(row['target_session_id'])
        if session is None or session.source not in INTERACTIVE_SOURCES:
            continue
        try:
            store.admissions.resolve_unknown(epoch=epoch, admission_id=row['admission_id'],
                                             generation=row['generation'], **_closing(store, row, LOST_TURN_NOTICE))
        except AuthorityRefusal as exc:
            logger.warning('Lost local turn %s left unknown: %s', row['admission_id'], exc.reason)
            continue
        settled += 1
        logger.info('Lost local turn %s on session %s settled interrupted (not replayed)',
                    row['admission_id'], row['target_session_id'])
    return settled


# A notice send is bounded and runs beside recovery, never inside it: a slow or stalled adapter must
# not hold up the next chat's queue (boot recovery walks every session in one pass).
_NOTICE_SEND_TIMEOUT_S = 60.0


async def _tell_chat(authority, ref, row, notice):
    """Send *notice* to the chat the lost message came from. Best effort: the settlement already
    committed (and its transcript says the same), so a failed send only costs the reminder."""
    from gateway.platforms.event import MessageEvent
    from gateway.session_envelope import restore_native_source
    from gateway.session_ingress import _execution_scope, deliver_response
    live = authority.sessions.get(ref.session_id)
    try:
        source = restore_native_source(row['payload'], authority.runner)
        adapter = authority.runner._adapter_for_source(source)
        if adapter is None or live is None:
            logger.warning('Lost chat turn %s settled, but no connected adapter could tell its chat',
                           row['admission_id'])
            return
        with await _execution_scope(authority, None):
            await deliver_response(adapter, MessageEvent(text='', source=source), live.route, f'⚠️ {notice}')
    except Exception:
        logger.warning('Lost chat turn %s settled, but telling its chat failed', row['admission_id'], exc_info=True)


def _dispatch_notice(authority, ref, row, notice):
    """Tell the chat on a tracked task of its own, bounded by ``_NOTICE_SEND_TIMEOUT_S``."""
    import asyncio
    tasks = getattr(authority, 'lost_turn_notices', None)
    if tasks is None:
        tasks = authority.lost_turn_notices = set()
    task = asyncio.get_running_loop().create_task(
        asyncio.wait_for(_tell_chat(authority, ref, row, notice), _NOTICE_SEND_TIMEOUT_S),
        name=f"lost-turn-notice:{row['admission_id']}")
    tasks.add(task)

    def finished(done):
        tasks.discard(done)
        # Consumes every outcome: an overdue send cancelled at shutdown is never joined (drain_lost_turn_notices).
        if not done.cancelled() and isinstance(done.exception(), TimeoutError):
            logger.warning('Lost chat turn %s settled, but its chat notice timed out after %.0fs',
                           row['admission_id'], _NOTICE_SEND_TIMEOUT_S)
    task.add_done_callback(finished)


#: How long a retiring owner waits for its pending lost-turn notices before its adapters go away.
NOTICE_SHUTDOWN_GRACE_S = 5.0


async def drain_lost_turn_notices(authority, grace: float = NOTICE_SHUTDOWN_GRACE_S) -> int:
    """Give the pending notice sends one absolute deadline (shutdown / unserve, before adapter
    teardown); at it, cancel the overdue ones and log each one, WITHOUT joining them: a send whose
    cancellation blocks (a rate-limit sleep, a cleanup waiting for disconnect) must not hold up the
    teardown. Their tracked done-callbacks consume the results. Returns how many were cancelled."""
    import asyncio
    pending = [task for task in getattr(authority, 'lost_turn_notices', ()) if not task.done()]
    if not pending:
        return 0
    _, late = await asyncio.wait(pending, timeout=grace)
    for task in late:
        task.cancel()
        logger.warning('Lost chat turn notice %s cancelled at shutdown after %.0fs: the chat was not told',
                       task.get_name().removeprefix('lost-turn-notice:'), grace)
    return len(late)


def _notify_committed(authority, ref, row, notice, record) -> None:
    """The winning resolution's commit callback (shielded with its write): tell the chat once."""
    if getattr(record, 'outcome', None) != 'interrupted':
        logger.info('Lost chat turn %s on session %s settled %s without a notice',
                    row['admission_id'], ref.session_id, getattr(record, 'outcome', None))
        return
    logger.info('Lost chat turn %s on session %s settled interrupted (not replayed); telling the chat',
                row['admission_id'], ref.session_id)
    _dispatch_notice(authority, ref, row, notice)


async def unknown_refusal_cleared(authority, ref, rechecked) -> tuple[bool, bool]:
    """A drain refused ``unknown_execution``: ``(retry the claim, rechecked)``. True when a lost turn
    settled here, or when the refusal is already stale (boot or a redelivery settled the turn between
    the claim and this read: no admission is ``unknown`` any more), retried once. A real current hold
    (an unknown row, or an unknown worker, which refuses the retry again) keeps the pause."""
    if await settle_unattended_unknown(authority, ref):
        return True, rechecked
    if not rechecked and not await unknown_admission_current(authority, ref):
        return True, True
    return False, rechecked


async def unknown_admission_current(authority, ref) -> bool:
    """Whether an admission on *ref* is still ``unknown`` right now (re-read before a drain pauses on
    an ``unknown_execution`` refusal that a concurrent settlement may already have made stale)."""
    import asyncio

    from gateway.session_persistence import authority_persistence
    store = authority_persistence(authority)
    rows = await asyncio.to_thread(store.admissions.list, session_id=ref.session_id)
    return any(record.status == 'unknown' for record in rows)


async def settle_unattended_unknown(authority, ref) -> bool:
    """An ``unknown`` head (a turn lost across a restart, or fenced in this owner, e.g. a lost managed
    worker): settle the self-settling ones through the owner's resolution. True when any settled (here
    or by a concurrent caller), so the drain re-reads its FIFO instead of pausing; a Desktop/TUI/API
    turn's ``unknown`` row still pauses it.

    A chat message settles with ``owner_settle``: exactly one caller wins the transition (a concurrent
    recovery, drain or redelivered message gets ``stale_generation``), and only the winner tells the
    chat: the turn was stopped, may have partly run and is not run again; the chat is not paused
    (#164405, #166028)."""
    import asyncio

    from gateway.session_persistence import authority_persistence
    from persistence.core.errors import AuthorityRefusal
    store = authority_persistence(authority)
    rows = await asyncio.to_thread(store.admissions.list, session_id=ref.session_id)
    settled = False
    for row, notice in _self_settling_unknown(rows):
        chat = not is_unattended(row)
        try:
            # The single notice is scheduled from the shielded commit callback, with the committed
            # record, so cancelling this caller can never leave a settled turn with no notice.
            await authority.resolve_unknown_as_owner(
                ref, row['admission_id'], row['generation'], owner_settle=chat,
                **await asyncio.to_thread(_closing, store, row, notice),
                on_commit=partial(_notify_committed, authority, ref, row, notice) if chat else None)
        except AuthorityRefusal as exc:
            if chat and exc.reason == 'stale_generation':
                settled = True  # another caller won this exact transition and owns its notice
                continue
            logger.warning('Lost admission %s left unknown: %s', row['admission_id'], exc.reason)
            continue
        settled = True
    return settled
