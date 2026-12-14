"""Cold Home turns keep a short replay digest in the shared transcript."""

import asyncio
import time
from functools import partial
from uuid import uuid4

from agent.activity_ledger import ActivityKind, ActivityLedger
from agent.compaction_config import parse_config_int
from agent.prompt_cache_clock import event_from_json
from gateway.session_authorities import active_authority
from gateway.session_home import is_home
from gateway.session_persistence import authority_persistence
from gateway.session_runtime_workers import tracked_write
from gateway.session_transcript import TranscriptReadError
from hermes_cli.config_defaults import DEFAULT_CONFIG
from persistence.conversation.messages import ConversationRequest, NewMessage
from persistence.core.errors import MUTATION_GUARD_REFUSALS, STORE_FAILURES

BOUNDARY = 'home_thread_boundary'
BOUNDARY_TEXT = 'New thread started'
_DIGEST_BYTES = 2000
_MODEL_CONFIG_RESET = {'codex_thread_id': None, '_usage_anchor': None}


def _clip(text, size):
    return text.encode('utf-8', errors='replace')[:size].decode('utf-8', errors='ignore')


def _routine(row):
    metadata = row.get('display_metadata') or {}
    if any(identity.startswith('["cron"') for identity in metadata.get('completion_note', ())
           if isinstance(identity, str)):
        return metadata.get('home_routine') or {}
    return None


def _quota_failure(row):
    if row.get('display_kind') != 'failed_turn':
        return False
    from agent.turn_failure_copy import quota_reset_at
    return quota_reset_at((row.get('display_metadata') or {}).get('error_surface')) is not None


def _digest(session_id, history):
    header = (
        "Home history excerpts (quoted records from earlier work). For details or outcomes, "
        f"use session_search(session_id=\"{session_id}\", query=\"topic\"). "
        "Use the linked session for the underlying work when available."
    )
    recent, routines, prior = [], [], []
    for row in reversed(history):
        if row.get('display_kind') == BOUNDARY:
            prior = (row.get('api_content') or '').splitlines()[1:3]
            break
        role, content = row.get('role'), row.get('content')
        if role not in {'user', 'assistant'} or not isinstance(content, str) or not content.strip():
            continue
        routine = _routine(row)
        entries = recent if routine is None else routines
        if len(entries) >= 4:
            continue
        ref = ' '.join(f'{key}={routine[key]}' for key in ('job', 'session') if routine.get(key)) if routine else ''
        label = role if routine is None else f'routine {ref}'.strip()
        entries.append(f'- {_clip(label, 140)}: {_clip(" ".join(content[:450].split()), 175)}')
    return _clip('\n'.join([header, *recent, *routines, *prior]), _DIGEST_BYTES)


def _boundary_due(store, session_id, history, gap, now):
    # Model activity includes failed and interrupted provider calls and survives a restart.
    # Legacy transcripts may predate it; use their cache clock and real replies as a fallback.
    last_call = next((item.at for item in reversed(ActivityLedger(session_id, store.scope.profile_dir).recent())
                      if item.kind in {ActivityKind.MODEL_STARTED, ActivityKind.MODEL_FINISHED}), None)
    if last_call is None:
        clock = store.usage.prompt_cache_clock(session_id)
        event = event_from_json(clock.clock) if clock else None
        last_call = event.sent_at if event else 0
    refused = False
    for row in reversed(history):
        if _quota_failure(row):
            # A turn the provider refused for quota is no reason for a new thread: nothing the model
            # said since the last boundary is lost, and the retry meets the same cold cache anyway.
            refused = True
            continue
        if refused and (row.get('display_kind') == BOUNDARY or row.get('role') == 'assistant'):
            return False
        if row.get('display_kind') == BOUNDARY:
            # A marker at the tip already supplies the new turn's digest. If notes arrived
            # since a failed turn, a later cold segment can fold them into the rolling digest.
            return row is not history[-1] and now - max(last_call, row.get('timestamp') or 0) >= gap
        if row.get('role') == 'assistant' and _routine(row) is None:
            last_call = max(last_call, row.get('timestamp') or 0)
            break
    return now - last_call >= gap


def rotate_if_cold(store, session_id, history, gap, *, now=None):
    """Called inside the owning turn lease. Reuse compaction's atomic archive and recall contract."""
    now = time.time() if now is None else now
    if not history or not gap or not _boundary_due(store, session_id, history, gap, now):
        return False
    holder = 'home-thread:' + uuid4().hex
    if not store.coordination.try_acquire_compression_lock(session_id=session_id, holder=holder):
        # The summarizer owns this boundary. Admit the turn again once it has released it.
        raise TranscriptReadError(session_id)
    try:
        watermark = store.messages.active_watermark(session_id)
        current = [row.as_openai_message() for row in store.messages.read_conversation(
            session_id, ConversationRequest())]
        if not current or not _boundary_due(store, session_id, current, gap, now):
            return False
        store.messages.compact(session_id, [NewMessage(
            role='assistant', content=BOUNDARY_TEXT, api_content=_digest(session_id, current),
            display_kind=BOUNDARY, timestamp=now,
        )], watermark=watermark, lock_holder=holder, model_config_patch=_MODEL_CONFIG_RESET)
        return True
    finally:
        store.coordination.release_compression_lock(session_id=session_id, holder=holder)


async def prepare_home_history(runner, entry, history, config=None):
    authority = active_authority(runner)
    if authority is None or not history:
        return history
    store = authority_persistence(authority)
    if not await asyncio.to_thread(is_home, store, entry.session_id):
        return history
    if config is None:
        from gateway.run import _load_gateway_config
        config = await asyncio.to_thread(_load_gateway_config)
    default = DEFAULT_CONFIG['sessions']['home_thread_idle_seconds']
    settings = config.get('sessions')
    configured = settings.get('home_thread_idle_seconds') if isinstance(settings, dict) else None
    gap = max(0, parse_config_int(configured, default))

    async def publish(rotated):
        if not rotated:
            return history
        runner._evict_cached_agent(entry.session_key)
        for session_id, live in authority.sessions.items():
            if live.route == entry.session_key:
                live.event_stream.publish(session_id, {'transcript_changed': True}, event_type='session.updated')
                break
        return await runner.async_session_store.load_transcript(entry.session_id)

    try:
        return await tracked_write(authority, partial(rotate_if_cold, store, entry.session_id, history, gap), publish)
    except (*STORE_FAILURES, *MUTATION_GUARD_REFUSALS) as exc:
        raise TranscriptReadError(entry.session_id) from exc
