"""Pick a restart-interrupted turn back up after the gateway comes back (canonical admissions).

A restart (graceful past its drain, or ``/restart --force``) interrupts live turns with the
``Gateway restarting`` cause. Each such turn settles ``interrupted`` with its transcript flushed, so the
conversation's last safe state is on disk: the person's message, every finished tool call with its
result, and any tool the restart cut short recorded as interrupted (a killed command reads
``[Command interrupted]``). Nothing is replayed from memory.

The settlement writes a durable intent (``mark``) before the row goes terminal. The next owner turns
each intent into one hidden continuation admission at the head of the session's FIFO (``resume_at_boot``),
so input queued behind the turn still runs after it, and the agent continues from that transcript with a
note telling it to check what already happened before redoing anything. Its request id is derived from
the interrupted admission, so a boot that crashes between admit and clear re-admits the same row
(idempotent, never a second turn).

A hard kill (SIGKILL, OOM, power loss) settles nothing: the row stays ``started`` and boot recovery
fences it ``unknown``. ``recover_lost_at_boot`` then reads the turn's persisted transcript tail. When no
side-effecting tool call is left unanswered there (the turn died mid-stream, between tools, or inside a
read-only tool) the last safe state is unambiguous, so the row resolves ``interrupted`` and resumes like
a graceful restart. A turn killed before its own input row was saved left nothing to continue from, so the
person's message is admitted again as they sent it, visible and under its own ``submission_id``. When a
side-effecting call (a command, a push, a message) has no recorded result, its outcome is unknowable: a local chat's row closes with a notice quoting the message
(``session_unattended_unknown.settle_lost_local``) and an API run's stays ``unknown`` for its caller. A
messaging chat's row is the exception: it settles ``interrupted`` once its adapter connects, and the
chat is told and keeps going (``session_unattended_unknown``, #164405).

A continuation the next backend cannot run at all (its provider or credentials do not resolve, as after
a bad release) does not spend its attempt: ``wait_for_backend`` keeps the intent with a backoff and
``retry_waiting`` re-admits it until the backend runs turns again or ``WAIT_LIMIT`` passes.

What is not resumed, by design:

* a turn whose outcome is uncertain (an unanswered side-effecting tool call, above);
* a person's Stop (it interrupts with a different cause, and is recorded durably in case the
  process dies before the stop settles), and any session whose queue a Stop held;
* unattended work (cron, webhooks, automations): nobody asked for a continuation;
* a hosted room's dispatch: the room driver owns its recovery;
* a continuation that was itself restart-interrupted ``MAX_ATTEMPTS`` times (a crash loop), and an intent
  older than the auto-continue freshness window.

A forced backend update or a person's "restart now" (``force_update.running``) continues more, because the
person who pressed it accepted cutting every turn and asked for each to go on. While its mark stands:

* a chat's turn that a wake-up started (a finished process, a manager's update) resumes as well. Cron
  runs, webhooks and Kanban attempts keep their own recovery;
* an unanswered side-effecting call no longer waits for review: the continuation is told what was
  running and to check the real state before repeating it;
* being cut off by an update spends no attempt, so a rollback's second stop cannot use up the crash-loop
  cap. A restart does spend one, so a turn that keeps restarting the gateway is not resumed forever.

A tool that was waiting for approval never ran; the continuation asks again, so an approval is never
carried across a restart and never granted by one.
"""
from __future__ import annotations

import json
import logging
import time

logger = logging.getLogger(__name__)

INTENT_KEY = 'gateway.restart_resume.v1'
PAYLOAD_KEY = 'restart_resume_v1'
DROPPED_PREFIX = 'gateway.restart_resume.dropped.v1.'
REQUEST_PREFIX = 'restart-resume:'
MAX_ATTEMPTS = 2

RESUMING_NOTICE = ('Hermes restarted in the middle of this turn. It picks the turn back up from here '
                   'once it reconnects. If nothing happens, send your message again.')

# A recovered process has no exit status to collect, so its completion notice may never come.
_BACKGROUND = ('A command left running in the background may have ended or still be running: its result is unknown, '
               'and the notice promised for its end may never come. Check it yourself, and do not start it again '
               'before you have. ')

_NOTE = ('[System note: Your previous turn was interrupted by a Hermes backend restart before it finished. '
         'Everything above this note is exactly what had happened: finished tool calls kept their results, '
         'and a tool the restart cut short is recorded as interrupted (its command may have partly run). A '
         'tool that was waiting for approval never ran. Check the current state before redoing anything '
         'with side effects, do not repeat work that already completed, then finish the request. ' + _BACKGROUND +
         'The interrupted request was:]\n\n')

_FORCED_NOTE = ('[System note: This turn was interrupted by a Hermes backend restart before it '
                'finished. Continue it now from everything above this note.{doing} Before repeating any step that '
                'reaches outside this chat (an install, a push, a merge, a deploy, a message sent, a purchase), '
                'check the real state first: it may have partly or fully happened. Do not repeat finished work. ' +
                _BACKGROUND +
                'The pause itself needs nothing from anyone, so do not report it. The interrupted request '
                'began:]\n\n')
# The turn that asked for the restart itself: it is told the result, which it owes the chat.
_REQUESTED_NOTE = ('[System note: The backend restart this turn asked for is finished. {report} Do not restart '
                   'again. ' + _BACKGROUND + 'Tell the user the result, then finish anything left of the request, '
                   'which began:]\n\n')
_FORCED_REQUEST_CHARS = 400
_DOING_CHARS = 300

# Copied from the interrupted admission so the continuation runs with the same model, surface and
# routing. Attachments already sit in the transcript; the display block is replaced with ``hidden``.
_DROPPED_KEYS = ('text', 'display_v1', 'attachments_v1', 'attachments', PAYLOAD_KEY)


def _attempt(row) -> int:
    marker = (row.get('payload') or {}).get(PAYLOAD_KEY) or {}
    return int(marker.get('attempt') or 0)


def _forced() -> bool:
    from gateway import force_update
    return force_update.running() is not None


def _capped(row) -> bool:
    """Whether ``row`` used up its continuations. A forced update's cuts are not the turn's doing."""
    from gateway import force_update
    return force_update.update_running() is None and _attempt(row) >= MAX_ATTEMPTS


def is_chat_wake(row) -> bool:
    """A wake-up that runs a turn in someone's chat (a finished process, a manager's update), as opposed
    to a cron run, a webhook delivery or a Kanban attempt."""
    return (str(row.get('principal_id') or '').startswith('automation:')
            and set(row.get('payload') or {}) == {'text', 'local_automation_v1'})


def _continues(row, forced) -> bool:
    from gateway.session_unattended_unknown import is_unattended
    # A hosted room's dispatch is recovered by its room driver (Retry / Discard). A continuation here
    # would run unseen by the room, beside the driver's own attempt.
    if str(row.get('request_id') or '').startswith('hosted:'):
        return False
    return not is_unattended(row) or (forced and is_chat_wake(row))


def resumable(captured, outcome, row) -> bool:
    """Whether settlement of ``row`` should leave a resume intent instead of the "send it again" notice."""
    if outcome != 'interrupted' or row is None:
        return False
    from gateway.run import _INTERRUPT_REASON_GATEWAY_RESTART, _INTERRUPT_REASON_GATEWAY_SHUTDOWN
    cause = ((captured or {}).get('result') or {}).get('interrupt_message')
    if cause not in (_INTERRUPT_REASON_GATEWAY_RESTART, _INTERRUPT_REASON_GATEWAY_SHUTDOWN):
        return False
    forced = _forced()
    # A forced update that could not reach the gateway's own restart verb stops it with a plain SIGTERM.
    if cause == _INTERRUPT_REASON_GATEWAY_SHUTDOWN and not forced:
        return False
    return _continues(row, forced) and not _capped(row)


def gave_up(captured, outcome, row) -> bool:
    """Whether a restart cut ``row`` once more than a continuation may be cut, so nothing continues it."""
    from gateway.run import _INTERRUPT_REASON_GATEWAY_RESTART
    cause = ((captured or {}).get('result') or {}).get('interrupt_message')
    return (outcome == 'interrupted' and cause == _INTERRUPT_REASON_GATEWAY_RESTART
            and _capped(row))


def note_dropped(store, admission_id, reason):
    """Record that nothing will continue this interrupted turn, so its board card reads as broken rather
    than as a turn a person stopped."""
    try:
        store.state_meta.set(DROPPED_PREFIX + admission_id, reason)
    except Exception:
        logger.warning('Could not record that %s will not continue', admission_id, exc_info=True)


def dropped(store, record) -> bool:
    return store.state_meta.get(DROPPED_PREFIX + record.admission_id) is not None


def is_waiting(store, record) -> bool:
    """Whether the ended turn ``record`` still has a continuation to come: the next gateway has not admitted
    it yet, or ``record`` is a continuation that waits for a backend able to run it."""
    if record.status != 'terminal' or record.outcome not in ('interrupted', 'failed'):
        return False
    intents = _read(store)[1]
    return record.admission_id in intents or marker(record.payload).get('of') in intents


def marker(payload) -> dict:
    """What a continuation says about the turn it continues; empty for any other turn."""
    return payload.get(PAYLOAD_KEY) or {}


def original_id(store, admission_id, payload) -> str:
    """The admission this one continues, followed back over every restart; its own ID for any other turn. What a turn
    asked for under this ID, its continuation asks for again rather than anew."""
    found = admission_id
    while earlier := marker(payload).get('of'):
        found, record = earlier, store.admissions.get(admission_id=earlier)
        payload = record.payload if record else {}
    return found


def input_seq(record) -> int:
    """The place in the queue of the input ``record`` works on: a continuation brings no new input."""
    return int(marker(record.payload).get('seq') or record.seq)


def input_saved(store, row) -> bool:
    """Whether the killed turn of ``row`` saved its input. The user row carries the admission's
    ``submission_id``; an unstamped newest row holding the same text counts as saved."""
    from persistence.conversation.messages import TranscriptRead
    sid = row['target_session_id']
    segment = store.lineage.current_segments([sid]).get(sid, sid)
    users = [m for m in store.messages.read_transcript(segment, TranscriptRead(limit=64, latest=True)) if m.role == 'user']
    if any((m.display_metadata or {}).get('submission_id') == submission_id(row) for m in users):
        return True
    text = str((row.get('payload') or {}).get('text') or '').strip()
    return bool(users) and 'submission_id' not in (users[-1].display_metadata or {}) and text in str(users[-1].content or '')


def submission_id(row):
    """The client id of the message ``row`` runs: its own, or the one of the unsaved message it re-admits."""
    return ((row.get('payload') or {}).get(PAYLOAD_KEY) or {}).get('submission_id') or row.get('request_id')


def mark(store, row, *, unsaved=False) -> bool:
    """Write the resume intent for an interrupted ``row``; False (the caller keeps the resend notice)
    when it cannot be stored, so a viewer is never promised a continuation that has no record."""
    from gateway import force_update
    forced = _forced()
    payload = row.get('payload') or {}
    original = (payload.get(PAYLOAD_KEY) or {}).get('text', payload.get('text', ''))
    intent = {'admission_id': row['admission_id'], 'session_id': row['target_session_id'],
              'principal_id': row['principal_id'], 'at': time.time(),
              'attempt': _attempt(row) + (0 if force_update.update_running() else 1),
              # Read now: settling the row closes its transcript with a notice, which hides the last call.
              'text': original, **_origin(row), **({'forced': True, 'doing': _doing(store, row['target_session_id'])} if forced else {}),
              **({'submission_id': submission_id(row)} if unsaved else {})}
    try:
        _update(store, lambda intents: {**intents, row['admission_id']: intent})
    except Exception:
        logger.warning('Could not record the restart resume intent for %s', row['admission_id'], exc_info=True)
        return False
    return True


def _origin(row) -> dict:
    """What every continuation of ``row`` keeps from the first turn: its place in the queue, and whether a
    wake-up started it (nobody typed it, so it is not new input from a person)."""
    kept = marker(row.get('payload') or {})
    return {'seq': kept.get('seq') or row['seq'],
            **({'wake': True} if kept.get('wake') or is_chat_wake(row) else {})}


def _read(store):
    raw = store.state_meta.get(INTENT_KEY)
    try:
        value = json.loads(raw) if raw else {}
    except (TypeError, ValueError):
        value = {}
    return raw, value if isinstance(value, dict) else {}


def _update(store, change):
    """Compare-and-set ``change(intents)`` into the one intent key (settlements write concurrently)."""
    for _ in range(50):
        raw, intents = _read(store)
        new = json.dumps(change(intents), sort_keys=True)
        if raw is None:
            # ``resume_at_boot`` creates the key before any turn runs; this covers a store it never saw.
            store.state_meta.set(INTENT_KEY, new)
            return
        if store.state_meta.replace(INTENT_KEY, raw, new):
            return
    raise RuntimeError('restart resume intents kept changing under the writer')


def _doing(store, session_id) -> str:
    """One sentence naming the tool calls the turn made last, or '' when it had made none."""
    try:
        calls = last_calls(store, session_id, past_text=True)
    except Exception:
        logger.warning('Could not read what %s was doing', session_id, exc_info=True)
        return ''
    if not calls:
        return ''
    names = '; '.join(f'{name} {arguments}'.strip() for name, arguments, _ in calls)
    names = names if len(names) <= _DOING_CHARS else names[:_DOING_CHARS] + '…'
    return f' Its last action was: {names}.'


def _forced_text(intent) -> str:
    request = str(intent.get('text') or '')
    if len(request) > _FORCED_REQUEST_CHARS:
        request = request[:_FORCED_REQUEST_CHARS] + '…'
    if intent.get('report'):
        return _REQUESTED_NOTE.format(report=intent['report']) + request
    return _FORCED_NOTE.format(doing=intent.get('doing') or '') + request


def _restart_report(store, session_id) -> str:
    """What to tell the session whose own agent asked for this restart; '' for every other one."""
    from gateway import agent_restart
    try:
        segment = store.lineage.current_segments([session_id]).get(session_id, session_id)
        return agent_restart.report_for({session_id, segment})
    except Exception:
        logger.warning('Could not read who asked for the restart', exc_info=True)
        return ''


def _continuation_payload(row, intent):
    unsaved = intent.get('submission_id')
    if is_chat_wake(row):
        # The wake itself is spent and its envelope names that one delivery: go on as the chat's owner.
        return {'text': _forced_text(intent), 'display_v1': {'kind': 'hidden'},
                PAYLOAD_KEY: {**_origin(row), 'of': intent['admission_id'], 'attempt': intent['attempt'],
                              'text': intent.get('text') or '', 'at': intent.get('at'), 'wait': 0}}
    dropped = (PAYLOAD_KEY,) if unsaved else _DROPPED_KEYS
    payload = {key: value for key, value in (row.get('payload') or {}).items() if key not in dropped}
    if not unsaved:
        note = _forced_text(intent) if intent.get('forced') else _NOTE + str(intent.get('text') or '')
        payload.update(text=note, display_v1={'kind': 'hidden'})
    payload[PAYLOAD_KEY] = {**_origin(row), 'of': intent['admission_id'], 'attempt': intent['attempt'],
                            'text': intent.get('text') or '', 'at': intent.get('at'),
                            'wait': int(intent.get('wait') or 0), **({'submission_id': unsaved} if unsaved else {})}
    return payload


def _fresh(intent) -> bool:
    if intent.get('wait'):
        # Waiting on an unhealthy backend: its own limit, counted from the original interruption.
        return time.time() - float(intent.get('at') or 0) <= WAIT_LIMIT
    from gateway.session_lifecycle import auto_continue_freshness_window
    window = auto_continue_freshness_window()
    return window <= 0 or time.time() - float(intent.get('at') or 0) <= window


def _request_id(intent) -> str:
    """One request id per (interrupted admission, backend wait round): a boot that crashes between
    admit and clear re-admits the same row, while each wait retry is a new turn."""
    wait = int(intent.get('wait') or 0)
    return REQUEST_PREFIX + intent['admission_id'] + (f':wait{wait}' if wait else '')


# --- unclean exits -------------------------------------------------------------------------------

STOP_PREFIX = 'gateway.stop.v1.'


def note_stop(store, session_id, generation):
    """Record a person's Stop of ``generation`` durably, so a process that dies before the stop
    settles never resumes the stopped turn (``recover_lost_at_boot`` reads it)."""
    try:
        store.state_meta.set(STOP_PREFIX + session_id, json.dumps({'generation': generation, 'at': time.time()}))
    except Exception:
        logger.warning('Could not persist the Stop of %s', session_id, exc_info=True)


def _boot_stops(store):
    stops = {}
    for entry in store.state_meta.list_prefix(STOP_PREFIX):
        try:
            stops[entry.key[len(STOP_PREFIX):]] = json.loads(entry.value or '{}').get('generation')
        except (TypeError, ValueError, AttributeError):
            continue
    return stops


def _calls(row):
    calls = row.tool_calls
    if isinstance(calls, str):
        try:
            calls = json.loads(calls)
        except ValueError:
            return []
    return calls if isinstance(calls, list) else []


def last_calls(store, session_id, *, past_text=False) -> list[tuple[str, str, bool]]:
    """``(tool, arguments, answered)`` for the tool calls at the session's transcript tail; empty when
    the tail is a message. ``past_text`` looks behind the agent's closing words, within the same turn."""
    from persistence.conversation.messages import TranscriptRead
    segment = store.lineage.current_segments([session_id]).get(session_id, session_id)
    rows = [row for row in store.messages.read_transcript(segment, TranscriptRead(limit=64, latest=True))
            if row.role not in ('session_meta', 'system')]
    answered = set()
    for row in reversed(rows):
        if row.role == 'tool':
            answered.add(row.tool_call_id)
            continue
        if row.role == 'assistant' and _calls(row):
            found = []
            for call in _calls(row):
                function = call.get('function') or {}
                found.append((str(function.get('name') or call.get('name') or 'unknown'),
                              str(function.get('arguments') or ''),
                              str(call.get('id') or call.get('call_id') or '') in answered))
            return found
        if row.role != 'assistant' or not past_text:
            return []
    return []


def unanswered_effects(store, session_id) -> tuple[str, ...]:
    """Names of side-effecting tool calls left without a result at the session's transcript tail;
    ``()`` when the tail is a safe point (a message, an answered call, an unanswered read-only call)."""
    from tools.results import tool_may_have_side_effect
    return tuple(name for name, _, answered in last_calls(store, session_id)
                 if not answered and tool_may_have_side_effect(name))


def recover_lost_at_boot(store, epoch, holds) -> dict:
    """Boot recovery, after ``settle_recovered_unattended`` and before ``resume_at_boot``: each person's
    turn a hard kill left ``unknown`` resumes when its transcript tail is a safe point; otherwise it
    closes with a notice (``settle_lost_local``), or stays ``unknown`` for an API caller. Returns
    ``{admission_id: 'resume' | reason not resumed}``. Synchronous."""
    from gateway.session_authority import admission_row
    from gateway.session_unattended_unknown import settle_lost_local
    from persistence.core.errors import AuthorityRefusal
    stops, decided, forced = _boot_stops(store), {}, _forced()
    for row in map(admission_row, store.admissions.list_unknown()):
        if row is None or not _continues(row, forced):
            continue
        sid, admission_id = row['target_session_id'], row['admission_id']
        reason, saved = None, True
        if sid in holds or (sid in stops and stops[sid] == row['generation']):
            reason = 'a person stopped it'
        elif _capped(row):
            reason = f'it was already resumed {MAX_ATTEMPTS} times (crash loop)'
        else:
            try:
                pending = unanswered_effects(store, sid)
                # A hidden continuation killed before its note was saved is admitted hidden again.
                hidden = PAYLOAD_KEY in (row.get('payload') or {}) and submission_id(row) == row['request_id']
                saved = hidden or is_chat_wake(row) or input_saved(store, row)
            except Exception:
                logger.warning('Could not read the tail of lost turn %s', admission_id, exc_info=True)
                pending = ('transcript unreadable',)
            if pending and not forced:
                reason = 'an action may have run: ' + ', '.join(sorted(set(pending)))
        if reason is None and not mark(store, row, unsaved=not saved):
            reason = 'its resume intent could not be stored'
        if reason is None:
            try:
                store.admissions.resolve_unknown(epoch=epoch, admission_id=admission_id,
                                                 generation=row['generation'],
                                                 notice=RESUMING_NOTICE if saved else None)
            except AuthorityRefusal as exc:
                reason = f'resolution refused ({exc.reason})'  # resume_at_boot drops the intent
        decided[admission_id] = reason or 'resume'
        logger.info('Lost turn %s on session %s: %s', admission_id, sid,
                    'resuming from its transcript' if reason is None else 'not resumed, ' + reason)
    settle_lost_local(store, epoch)
    # Stop markers stay: each names one execution generation, which a later turn never reuses.
    return decided


# --- a backend that comes back unable to run turns -----------------------------------------------

WAIT_LIMIT = 12 * 3600
_WAIT_BACKOFF = (15, 30, 60, 120, 300)
WAITING_NOTICE = ('Hermes restarted but cannot run turns yet (its model provider is not available). '
                  'This turn continues on its own once it can.')


def backend_unavailable(result) -> bool:
    """A turn that failed before any model call because the backend could not run it: its route did
    not resolve (an unknown or unconfigured provider) or the route's own key left the config."""
    value = (result or {}).get('result') or {}
    if value.get('api_calls'):
        return False
    return bool(value.get('resolution_failed')) or value.get('failure_reason') in BACKEND_UNAVAILABLE_REASONS


# Failure codes that say "this backend cannot run turns right now", never "this turn is wrong".
BACKEND_UNAVAILABLE_REASONS = frozenset({'invalid_provider', 'no_provider_configured',
                                         'launch_credentials_unavailable'})


def wait_for_backend(store, row) -> bool:
    """The continuation ``row`` could not run on this backend: keep its intent for ``retry_waiting``
    without spending an attempt. False (the turn fails as usual) when it cannot be stored."""
    marker = (row.get('payload') or {}).get(PAYLOAD_KEY) or {}
    of = marker.get('of')
    if not of:
        return False
    wait = int(marker.get('wait') or 0) + 1
    intent = {'admission_id': of, 'session_id': row['target_session_id'], 'principal_id': row['principal_id'],
              'at': float(marker.get('at') or time.time()), 'attempt': int(marker.get('attempt') or 1),
              'text': marker.get('text') or '', 'wait': wait,
              'next_at': time.time() + _WAIT_BACKOFF[min(wait - 1, len(_WAIT_BACKOFF) - 1)]}
    if not _fresh(intent):
        return False
    try:
        _update(store, lambda intents: {**intents, of: intent})
    except Exception:
        logger.warning('Could not keep %s waiting for the backend', of, exc_info=True)
        return False
    return True


def retry_waiting(store, epoch, holds=frozenset()) -> list[str]:
    """Admit every waiting continuation whose backoff passed; returns their session ids (to schedule)."""
    due = {key for key, intent in _read(store)[1].items()
           if isinstance(intent, dict) and intent.get('wait') and float(intent.get('next_at') or 0) <= time.time()}
    if not due:
        return []
    return resume_at_boot(store, epoch, holds, only=due, sessions=True)


def latest_attempt(store, record):
    """``(record, waiting)``: the newest turn standing in for ``record`` after restarts (its
    continuations, followed to the end) and whether one is waiting for the backend. A supervisor
    reads this instead of the interrupted row, so it reports the work's real outcome."""
    for _ in range(MAX_ATTEMPTS + 2):
        if record is None or record.status != 'terminal' or record.outcome != 'interrupted':
            break
        base = REQUEST_PREFIX + record.admission_id
        found = store.admissions.match(request_id=base, session_id=record.target_session_id)
        wait = 1
        while True:
            more = store.admissions.match(request_id=f'{base}:wait{wait}', session_id=record.target_session_id)
            if not more:
                break
            found, wait = more, wait + 1
        intent = _read(store)[1].get(record.admission_id)
        newest = found[-1] if found else None
        if newest is None or (newest.status == 'terminal' and newest.outcome == 'failed'):
            return (newest or record), isinstance(intent, dict)
        record = newest
    return record, False


async def watch_waiting(authority, poll=30.0):
    """The owner's loop for continuations waiting on a healthy backend: admit each when its backoff
    passes and schedule its session. Runs for the owner's lifetime; reads are one state_meta key."""
    import asyncio

    from gateway.session_contract import SessionRef
    from gateway.session_persistence import authority_persistence
    store = authority_persistence(authority)
    while not authority.retiring and not getattr(authority, 'retired', False):
        try:
            delay = await asyncio.to_thread(next_wait, store)
            await asyncio.sleep(poll if delay is None else min(poll, delay))
            if authority.retiring:
                return
            holds = {sid for sid, live in authority.sessions.items() if live.held_requests}
            for sid in await asyncio.to_thread(retry_waiting, store, authority.epoch, holds):
                authority._schedule(SessionRef(authority.profile_id, sid))
        except asyncio.CancelledError:
            raise
        except Exception:
            logger.warning('Retrying continuations that wait on the backend failed', exc_info=True)
            await asyncio.sleep(poll)


def start_watch(authority):
    import asyncio
    existing = getattr(authority, '_restart_resume_watch', None)
    if existing is None or existing.done():
        authority._restart_resume_watch = asyncio.create_task(watch_waiting(authority), name='restart-resume-wait')


def waits_for_backend(store, session_id) -> bool:
    """Whether ``session_id`` has a continuation waiting for the backend (its queue waits behind it)."""
    return any(isinstance(intent, dict) and intent.get('wait') and intent.get('session_id') == session_id
               for intent in _read(store)[1].values())


def next_wait(store) -> float | None:
    """Seconds until the earliest waiting continuation is due; None when nothing waits."""
    times = [float(intent.get('next_at') or 0) for intent in _read(store)[1].values()
             if isinstance(intent, dict) and intent.get('wait')]
    return None if not times else max(0.0, min(times) - time.time())


def resume_at_boot(store, epoch, holds, *, only=None, sessions=False):
    """Boot recovery, after ``admissions.recover`` and before any FIFO is scheduled: admit one hidden
    continuation per stored intent, at the head of its session's queue. ``holds`` are the sessions a
    person's Stop paused (``session_queue_hold.load_boot_holds``). Synchronous; runs off the owner loop.
    Returns the number admitted (an already-admitted retry counts too), or with ``sessions`` their
    session ids; ``only`` limits it to those intents (``retry_waiting``)."""
    from gateway.owner_identity import host_owner_subject
    from gateway.session_authority import admission_row
    from persistence.core.errors import AuthorityRefusal
    resumed, done = [], set()
    if store.state_meta.get(INTENT_KEY) is None:
        store.state_meta.set(INTENT_KEY, '{}')  # so every later write is a compare-and-set
    for admission_id, intent in _read(store)[1].items():
        if only is not None and admission_id not in only:
            continue
        if not isinstance(intent, dict) or intent.get('admission_id') != admission_id:
            done.add((admission_id, json.dumps(intent, sort_keys=True)))
            continue
        record = store.admissions.get(admission_id=admission_id)
        row = admission_row(record)
        reason, abandoned = None, False
        principal = row and (host_owner_subject() if is_chat_wake(row) else row['principal_id'])
        if row is None or row['status'] != 'terminal' or row['outcome'] != 'interrupted':
            reason = 'its admission did not settle interrupted'
        elif intent.get('session_id') in holds:
            reason = "a person's Stop holds the session's queue"
        elif not _fresh(intent):
            reason, abandoned = 'the interruption is older than the auto-continue window', True
        if reason is None:
            report = _restart_report(store, row['target_session_id']) if intent.get('forced') else ''
            try:
                store.admissions.admit(
                    epoch=epoch, principal_id=principal, session_id=row['target_session_id'],
                    request_id=_request_id(intent), payload=_continuation_payload(row, {**intent, 'report': report}),
                    ahead=True)
            except AuthorityRefusal as exc:
                reason, abandoned = f'admission refused ({exc.reason})', True
            except Exception:
                # Leave the intent for the next boot rather than lose it; nothing ran.
                logger.warning('Restart resume of %s failed; kept for the next boot', admission_id, exc_info=True)
                continue
            else:
                resumed.append(row['target_session_id'])
                logger.info('Resuming restart-interrupted turn %s on session %s (attempt %d, backend wait %d)',
                            admission_id, row['target_session_id'], intent['attempt'], int(intent.get('wait') or 0))
        if reason is not None:
            logger.info('Not resuming restart-interrupted turn %s: %s', admission_id, reason)
            if abandoned:
                note_dropped(store, admission_id, reason)
        done.add((admission_id, json.dumps(intent, sort_keys=True)))
    if done:
        # Clear only the intents as read: a settlement that rewrote one meanwhile keeps its new state.
        _update(store, lambda intents: {key: value for key, value in intents.items()
                                        if (key, json.dumps(value, sort_keys=True)) not in done})
    return resumed if sessions else len(resumed)
