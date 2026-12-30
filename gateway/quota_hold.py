"""Machine wakes wait out a provider quota that is known to be exhausted.

A turn that failed with a quota/rate-limit error naming a reset time stores that time on its
``failed_turn`` row (``display_metadata.error_surface.resets_at``). While it is in the future, and
nothing after it proves the limit lifted (a reply, or a changed model), a process/heartbeat notice
for that session would only run another turn that fails the same way, store another failed row and
(on Home) another "New thread started" boundary. Such a notice is held in memory instead, coalesced
with the others, and admitted as ONE wake once the hold lapses. A user-typed prompt never comes
through here.
"""
import asyncio
import logging
import time

from gateway import usage_hold
from gateway.session_persistence import authority_persistence
from persistence.conversation.messages import ConversationRequest

logger = logging.getLogger(__name__)

POLL_SECONDS = 5.0
_RETRIES = 5
_BOUNDARY = 'home_thread_boundary'
_now = time.time  # tests move the clock here


def quota_until(store, session_id, now=None):
    """``(resets_at, error_surface)`` while the session's latest turn outcome is a quota failure whose
    reset is still ahead, else None: a later reply, a passed reset or a different model ends it."""
    from agent.turn_failure_copy import quota_reset_at
    now = _now() if now is None else now
    for row in reversed(store.messages.read_conversation(session_id, ConversationRequest())):
        if row.role in ('user', 'tool') or row.display_kind == _BOUNDARY:
            continue  # inputs that arrived after the failure, and rotation markers
        if row.role != 'assistant' or row.display_kind != 'failed_turn':
            return None
        surface = (row.display_metadata or {}).get('error_surface')
        if not isinstance(surface, dict):
            return None
        until = quota_reset_at(surface)
        if until is None or until <= now:
            return None
        session = store.sessions.get(session_id)
        model = getattr(session, 'model', None)
        if model and surface.get('model') and model != surface['model']:
            return None
        return until, surface
    return None


class _Held:
    def __init__(self):
        self.items = {}  # admission identity -> (event, evt); a redelivery replaces itself
        self.task = None
        self.adapter = None


def _fold(items):
    """One event for every held notice: the first one's routing, every notice's text."""
    from gateway.session_automation import _FOLD_HEADER, _FOLD_HEADER_RE
    from gateway.run_notifications import INTERNAL_NOTIFICATION_FOOTER, _mark_internal_notification
    (first_identity, (event, evt)), rest = next(iter(items.items())), list(items.items())[1:]
    evt = {key: value for key, value in evt.items() if key != '_replaces'}  # the tick it replaced is long gone
    if not rest:
        return event, evt, first_identity
    def body(text):
        text = text.rstrip().removesuffix(INTERNAL_NOTIFICATION_FOOTER).rstrip()
        folded = _FOLD_HEADER_RE.match(text)
        return text[folded.end():] if folded else text
    identities = sorted(items)
    header = _FOLD_HEADER.format(count=len(identities)).replace(
        'while this session was busy', 'while the model quota was exhausted')
    event.text = _mark_internal_notification('\n\n'.join([header, *(body(e.text) for _id, (e, _v) in items.items())]))
    event.metadata['automation_identities'] = identities
    event.metadata.pop('heartbeat_tick', None)
    if event.metadata.get('display_kind') == 'process_complete':
        from agent.completion_notices.rendering import process_completion_display_text
        event.metadata['display_text'] = process_completion_display_text([{}] * len(identities))
    else:
        event.metadata.pop('display_kind', None)
        event.metadata.pop('display_text', None)
        event.metadata.pop('plugin_card', None)
    return event, evt, first_identity


def _blocked(authority, session_id):
    """``quota_until``, and also while a usage hold is open: its continuation is the only thing that runs."""
    if usage_hold.holding(authority, session_id):
        return _now() + POLL_SECONDS, {}
    return quota_until(authority_persistence(authority), session_id)


async def _release(runner, authority, key, state, admit):
    failures = 0
    while state.items:
        blocked = await asyncio.to_thread(_blocked, authority, key)
        if blocked is not None:
            await asyncio.sleep(min(POLL_SECONDS, max(blocked[0] - _now(), 0.05)))
            continue
        items, state.items = state.items, {}
        event, evt, identity = _fold(items)
        try:
            await admit(runner, authority, state.adapter, event, evt, identity)
        except Exception:
            failures += 1
            logger.warning("Held quota wake for session %s not admitted (attempt %d)", key, failures, exc_info=True)
            state.items = {**items, **state.items}
            if failures >= _RETRIES:
                state.items = {}
                return
            await asyncio.sleep(POLL_SECONDS)
    state.task = None


async def hold_if_exhausted(runner, authority, adapter, event, evt, identity, session_id, admit):
    """True when the notice was held (the caller treats it as accepted: it is delivered later)."""
    held = runner.__dict__.setdefault('_quota_held', {})
    state = held.get(session_id)
    if state is None or not state.items:
        blocked = await asyncio.to_thread(_blocked, authority, session_id)
        if blocked is None:
            return False
    state = held.setdefault(session_id, _Held())
    state.items[identity] = (event, evt)
    state.adapter = adapter
    if state.task is None or state.task.done():
        state.task = asyncio.get_running_loop().create_task(
            _release(runner, authority, session_id, state, admit))
    logger.info("Holding notice %s for session %s: model quota exhausted", identity, session_id)
    return True
