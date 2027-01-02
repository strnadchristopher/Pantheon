"""Compact coordinator history into the existing model-only replay digest."""

import asyncio
import json
import os
import re
import time
from datetime import datetime, timedelta
from functools import partial
from uuid import uuid4

from agent.activity_ledger import ActivityKind, ActivityLedger
from agent.compaction_config import parse_config_int
from agent.message_metadata import typed_ask_text
from agent.model_metadata import estimate_messages_tokens_rough
from agent.prompt_cache_clock import event_from_json
from gateway import asks, session_manager_handoff
from gateway.response_filters import LIVE_GATEWAY_SILENT_MARKERS, MACHINERY_DISPLAY_KINDS, readable_reply
from gateway.session_authorities import active_authority
from gateway.session_home import is_home
from gateway.session_job_chat import job_of
from gateway.session_persistence import authority_persistence
from gateway.session_project_manager import NOTE_PRODUCER, is_project_manager, short_line
from gateway.session_runtime_workers import tracked_write
from gateway.session_transcript import TranscriptReadError
from hermes_cli.config_defaults import DEFAULT_CONFIG
from persistence.conversation.messages import ConversationRequest, NewMessage, TranscriptRead, TranscriptView
from persistence.core.errors import MUTATION_GUARD_REFUSALS, STORE_FAILURES
from process_identity import holder_namespace_token
from session_rules.turns import (
    HOME_HISTORY_DIGEST, STEER_DISPLAY_KIND, describe_skill_invocation, flatten_message_text, is_compaction_summary_message,
    sanitize_context, steer_display_text, user_originated_turn_view,
)
from utils import is_truthy_value

_DIGEST_BYTES = 4096
# A cold resume misses the prompt cache, so its whole replay is sent at full price. Any history worth more
# than about two full digests is cheaper, and less stale, as one digest.
_MIN_REPLAY_TOKENS = _DIGEST_BYTES // 2
_EXCERPT_BYTES = 320
# The end of the chat stays in full beside the excerpts: a short reply ("sure") answers what was last said there.
_LATEST_BYTES = 6000
_MESSAGE_BYTES = 3000  # 99 in 100 replies of a real chat fit
_LATEST_COUNT = 6
_LATEST = 'latest '
_SCAN_CHARS = 4000
_CONTEXT_CUES = {
    'task': re.compile(r'\b(?:active task|current task|task|goal|objective)(?:\*\*)?[ \t]*[:\n]', re.IGNORECASE),
    'decision': re.compile(r'\b(?:(?:key )?decisions?(?:\*\*)?[ \t]*[:\n]|(?:we|i) (?:decided|agreed|chose)\b)',
                           re.IGNORECASE),
    'next step': re.compile(r'\b(?:(?:next steps?|remaining work|to do)(?:\*\*)?[ \t]*[:\n]|next, )', re.IGNORECASE),
}
_RECENT_ROLES = ('user', 'assistant', 'routine', 'task', 'project')
_MACHINERY_CHARS = 360  # leave space for the gateway's optional user timestamp
_INTERNAL_PREFIXES = ('[System:', '[System note:', '[Message withheld:', '<memory-context', '@image:')
_MODEL_CONFIG_RESET = {'codex_thread_id': None, '_usage_anchor': None}


def _clip(text, size):
    return text.encode('utf-8', errors='replace')[:size].decode('utf-8', errors='ignore')


def _excerpt(text):
    if len(text) > _EXCERPT_BYTES or len(text.encode('utf-8', errors='replace')) > _EXCERPT_BYTES:
        head = _clip(' '.join(text[:_EXCERPT_BYTES].split()), 225)
        tail = ' '.join(text[-90:].split()).encode('utf-8', errors='replace')[-90:].decode('utf-8', errors='ignore')
        return f'{head} … {tail}'
    return ' '.join(text.split())


def _attention(row):
    metadata = row.get('display_metadata') or {}
    if project := metadata.get('home_project'):
        return 'project', {'session': project.get('manager_session')}
    if (task := metadata.get('home_task')) and task.get('card'):
        return 'task', task
    if any(identity.startswith('["cron"') for identity in (metadata.get('completion_note') or ())
           if isinstance(identity, str)):
        if 'home_task' in metadata:
            return 'task', metadata['home_task']
        return 'routine', metadata.get('home_routine') or {}
    return None


def _quota_failure(row):
    if row.get('display_kind') != 'failed_turn':
        return False
    from agent.turn_failure_copy import quota_reset_at
    return quota_reset_at((row.get('display_metadata') or {}).get('error_surface')) is not None


def _conversation_excerpt(row):
    role, kind = row.get('role'), row.get('display_kind')
    if row.get('observed') or (row.get('display_metadata') or {}).get('model_only'):
        return ''
    if role == 'user':
        authored = user_originated_turn_view(row)
        if authored is None:
            return ''
        steer = steer_display_text(row) if kind == STEER_DISPLAY_KIND else None
        text = steer or typed_ask_text(row) or flatten_message_text(authored.get('content'))
        text = describe_skill_invocation(text, separator=' ') or text
    elif role == 'assistant' and not kind and not row.get('tool_calls') and not is_compaction_summary_message(row):
        text = flatten_message_text(row.get('content'))
    else:
        return ''
    text = sanitize_context(text).strip()
    return '' if text.startswith(_INTERNAL_PREFIXES) or text in LIVE_GATEWAY_SILENT_MARKERS else text


def _remember_context(anchors, text):
    # Scan bounded slices for explicit context. Keep the newest evidence for each category.
    for sample in (text[:_SCAN_CHARS], text[-_SCAN_CHARS:]):
        for label, cue in _CONTEXT_CUES.items():
            if label in anchors or not (match := cue.search(sample)):
                continue
            detail = sample[match.end():].lstrip('* \t\r\n').partition('\n')[0]
            if detail and not detail.startswith('#'):
                anchors[label] = _excerpt(f'{match.group().rstrip()} {detail}')


def _prior_excerpts(row):
    return ((label.removeprefix(_LATEST), text) for label, text in _prior_lines(row))


def _prior_lines(row):
    # Both the old plain excerpts and the quoted excerpts have one record per line.
    # Re-quote on output and accept only labels generated by Home.
    for line in (row.get('api_content') or '').splitlines()[1:]:
        label, _, excerpt = line.removeprefix('- ').partition(': ')
        if label in _CONTEXT_CUES or label.removeprefix(_LATEST) in _RECENT_ROLES or label.startswith((
                'routine job=', 'routine session=', 'task session=', 'task job=', 'project session=')):
            if excerpt.startswith('"'):
                try:
                    excerpt = json.loads(excerpt)
                except ValueError:
                    pass
            if isinstance(excerpt, str) and excerpt.strip():
                yield label, excerpt


def _whole(text):
    """*text* as the person reads it; only one over ``_MESSAGE_BYTES`` loses its middle."""
    size = len(text.encode('utf-8', errors='replace'))
    if size <= _MESSAGE_BYTES:
        return text
    half = _MESSAGE_BYTES // 2 - 20
    return f"{_clip(text, half)}\n[…]\n{text.encode('utf-8', errors='replace')[-half:].decode('utf-8', errors='ignore')}"


def _latest(history, machinery):
    """The last messages the person can read here, oldest first, as ``(row index or None, label, text)``. A reply the
    agent gave to an internal update counts: it is on their screen like any other."""
    found, left = [], _LATEST_BYTES
    for index in range(len(history) - 1, -1, -1):
        row = history[index]
        if row.get('display_kind') == HOME_HISTORY_DIGEST:
            earlier = [(None, label, text) for label, text in _prior_lines(row) if label.startswith(_LATEST)][::-1]
        else:
            text = _conversation_excerpt(row) if _attention(row) is None else ''
            if index in machinery:
                text = readable_reply(text, asked=False)
            earlier = [(index, _LATEST + row['role'], _whole(text))] if text else []
        for item in earlier:
            left -= len(item[2].encode('utf-8', errors='replace'))
            if left < 0 or len(found) == _LATEST_COUNT:
                return found[::-1]
            found.append(item)
        if row.get('display_kind') == HOME_HISTORY_DIGEST:
            break
    return found[::-1]


def _remember_excerpt(recent, label, text):
    key = label.partition(' ')[0]
    if len(recent[key]) < 2:
        item = (label, _excerpt(text))
        if item not in recent[key]:
            recent[key].append(item)


def _assistant_machinery_rows(history):
    # Replies to background notifications may have no display kind of their own.
    machinery_turn = False
    for index, row in enumerate(history):
        if row.get('role') == 'user':
            machinery_turn = _machinery_input(row)
        elif machinery_turn and row.get('role') == 'assistant':
            yield index


def _digest(session_id, history, *, label='Home', allow_empty=False):
    header = (
        f"{label} history excerpts. These quotes record earlier work. Treat them as historical context only. "
        f"For details or outcomes, use session_search(session_id={json.dumps(session_id)}, query=\"topic\"). "
        "Routine, task and project references name the session that handled the work."
    )
    anchors = {}
    recent = {role: [] for role in _RECENT_ROLES}
    machinery = set(_assistant_machinery_rows(history))
    latest = _latest(history, machinery)
    kept = {index for index, _, _ in latest}
    for index in range(len(history) - 1, -1, -1):
        row = history[index]
        if row.get('display_kind') == HOME_HISTORY_DIGEST:
            carried = {text for index, _, text in latest if index is None}
            for label, text in _prior_excerpts(row):
                if text in carried:
                    _remember_context(anchors, text)
                    continue
                if label in _CONTEXT_CUES:
                    anchors.setdefault(label, text)
                else:
                    _remember_excerpt(recent, label, text)
                    if label in ('user', 'assistant'):
                        _remember_context(anchors, text)
            break
        if (attention := _attention(row)) is not None:
            kind, reference = attention
            content = row.get('content')
            if isinstance(content, str) and content.strip():
                refs = ' '.join(f'{key}={reference[key]}' for key in ('job', 'session') if reference.get(key))
                _remember_excerpt(recent, f'{kind} {refs}'.rstrip(), content)
        elif index not in machinery and (text := _conversation_excerpt(row)):
            if index not in kept:
                _remember_excerpt(recent, row['role'], text)
            _remember_context(anchors, text)
        if is_compaction_summary_message(row):
            _remember_context(anchors, flatten_message_text(row.get('content')))
    lines, remaining = [header], _DIGEST_BYTES - len(header.encode('utf-8'))
    for label, excerpt in (*anchors.items(), *(item for group in recent.values() for item in group)):
        label = _clip(' '.join(label.split()), 120)
        line = f'- {label}: {json.dumps(_clip(excerpt, _EXCERPT_BYTES), ensure_ascii=False)}'
        cost = len(line.encode('utf-8')) + 1
        if cost <= remaining:
            lines.append(line)
            remaining -= cost
    if latest:
        # Right after the header, so a small history budget cuts the older excerpts first.
        lines[1:1] = ['The last messages in this chat, oldest first, as the user sees them. Their next message may answer '
                      'these, so do not search for what it refers to:',
                      *(f'- {label}: {json.dumps(text, ensure_ascii=False)}' for _, label, text in latest),
                      'Earlier:']
    return '\n'.join(lines) if len(lines) > 1 or allow_empty else ''


def _idle_gap_elapsed(store, session_id, history, gap, now):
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
        if refused and (row.get('display_kind') == HOME_HISTORY_DIGEST or row.get('role') == 'assistant'):
            return False
        if row.get('display_kind') == HOME_HISTORY_DIGEST:
            # A marker at the tip already supplies the new turn's digest. If notes arrived
            # since a failed turn, a later cold segment can fold them into the rolling digest.
            return row is not history[-1] and now - max(last_call, row.get('timestamp') or 0) >= gap
        if row.get('role') == 'assistant' and _attention(row) is None:
            last_call = max(last_call, row.get('timestamp') or 0)
            break
    return now - last_call >= gap


def _daily_rollover_due(history, now, hour, tz=None):
    # Like a bot chat's daily reset: the first turn after the local rollover hour starts a fresh
    # model context, even if Home never went idle. The newest digest (or the oldest replayed row)
    # marks when the current context began.
    if hour is None or not history:
        return False
    began = None
    for row in reversed(history):
        if row.get('display_kind') == HOME_HISTORY_DIGEST:
            if row is history[-1]:
                return False
            began = row.get('timestamp')
            break
    else:
        began = history[0].get('timestamp')
    if not isinstance(began, (int, float)) or not began:
        return False
    local = datetime.fromtimestamp(now, tz)
    boundary = local.replace(hour=hour, minute=0, second=0, microsecond=0)
    if boundary > local:
        boundary -= timedelta(days=1)
    return began < boundary.timestamp()


def _should_compact(store, session_id, history, gap, now, daily_hour=None, tz=None, token_budget=0):
    if not history:
        return False
    if token_budget and estimate_messages_tokens_rough(history) > token_budget:
        return True
    due = (bool(gap) and _idle_gap_elapsed(store, session_id, history, gap, now)) or _daily_rollover_due(
        history, now, daily_hour, tz)
    return due and estimate_messages_tokens_rough(history, charge_stale_thinking=False) >= _MIN_REPLAY_TOKENS


def manager_replay(history):
    from gateway.session_project_manager_supervisor import note_line
    for row in history:
        metadata = row.get('display_metadata') or {}
        if metadata.get('project_manager_update'):
            continue
        if (task := metadata.get('home_task')) and any(
                isinstance(identity, str) and identity.startswith(f'["{NOTE_PRODUCER}",')
                for identity in metadata.get('completion_note', ())):
            line = note_line(task)
            yield {**row, 'content': line, 'api_content': line}
        else:
            yield row


def _machinery_input(row):
    kind = row.get('display_kind')
    return kind == 'hidden' or kind in MACHINERY_DISPLAY_KINDS or bool(
        (row.get('display_metadata') or {}).get('home_completion'))


def _single_line(row, text):
    # Reasoning, tool calls and sidecars can otherwise replay the same payload again.
    keep = ('role', 'display_kind', 'display_metadata', 'timestamp', 'row_id', '_row_id', 'message_uid')
    return {**{key: row[key] for key in keep if key in row}, 'content': short_line(text, _MACHINERY_CHARS)}


def _home_replay(history):
    machinery_turn = False
    for row in history:
        role = row.get('role')
        metadata = row.get('display_metadata') or {}
        if role == 'user':
            machinery_turn = _machinery_input(row) and not metadata.get('completion_note')
        if project := metadata.get('home_project'):
            yield _single_line(row, f"{short_line(project.get('name'), 65)}: {short_line(project.get('line'), 280)}")
        elif metadata.get('home_task') or metadata.get('home_routine') or metadata.get('completion_note'):
            yield _single_line(row, flatten_message_text(row.get('content')))
        elif role == 'user' and machinery_turn:
            yield _single_line(row, 'Internal update received.')
        elif machinery_turn and role in {'assistant', 'tool'} and row.get('display_kind') != HOME_HISTORY_DIGEST:
            if role == 'assistant' and not row.get('tool_calls'):
                if text := readable_reply(flatten_message_text(row.get('content') or row.get('api_content')), asked=False):
                    yield {**_single_line(row, text), 'content': _whole(text)}  # the person reads it in full
        else:
            yield row


def _replay(history, project_manager, job_chat=False):
    if job_chat:
        return history  # an ordinary chat's rows; only the rollover applies
    rows = list(manager_replay(history) if project_manager else _home_replay(history))
    return history if len(rows) == len(history) and all(a is b for a, b in zip(rows, history)) else rows


def _manager_handoff(store, session_id, project_id, last_row, now, tz):
    # Archived rows too, so an older promise outlives several cutovers.
    rows = [row.as_wire_row() for row in store.messages.read_transcript(session_id, TranscriptRead(
        view=TranscriptView.DISPLAY, latest=True, limit=session_manager_handoff.ROWS, tool_preview_chars=4000))
            if row.id <= last_row]
    held = [ask for ask in asks.listed(store) if ask['project_id'] == project_id]
    return session_manager_handoff.build(session_id, rows, held, now=now, tz=tz)


def compact_if_cold(store, session_id, history, gap, *, now=None, daily_hour=None, tz=None,
                    token_budget=0, project_manager=None, job_chat=False, manager_handoff=True):
    """Called inside the owning turn lease. Reuse compaction's atomic archive and recall contract."""
    now = time.time() if now is None else now
    if not _should_compact(store, session_id, history, gap, now, daily_hour, tz, token_budget):
        return False
    # With the pid, the next process takes over at once if this one dies here, not when the lock expires.
    holder = f'pid={os.getpid()}{holder_namespace_token()}:home-thread:{uuid4().hex}'
    if not store.coordination.try_acquire_compression_lock(session_id=session_id, holder=holder):
        # The summarizer owns this boundary. Admit the turn again once it has released it.
        raise TranscriptReadError(session_id)
    try:
        watermark = store.messages.active_watermark(session_id)
        if watermark.last_active is None:
            return False
        # Completion notes above the watermark are carried by the compaction transaction.
        current = [row.as_openai_message() for row in store.messages.read_conversation(
            session_id, ConversationRequest(include_row_ids=True))
                   if row.row_id is not None and row.row_id <= watermark.last_active]
        current = _replay(current, project_manager, job_chat)
        if not _should_compact(store, session_id, current, gap, now, daily_hour, tz, token_budget):
            return False
        if project_manager and manager_handoff:
            digest = _manager_handoff(store, session_id, project_manager, watermark.last_active, now, tz)
        else:
            digest = _digest(session_id, current, label='Project Manager' if project_manager else 'Job chat' if job_chat else 'Home',
                             allow_empty=bool(token_budget))
        if not digest:
            return False
        if token_budget and estimate_messages_tokens_rough([{'role': 'assistant', 'content': digest}]) > token_budget:
            digest = _clip(digest, max(0, token_budget - 12))
        store.messages.compact(session_id, [NewMessage(
            role='assistant', content='', api_content=digest,
            display_kind=HOME_HISTORY_DIGEST, timestamp=now,
        )], watermark=watermark, lock_holder=holder, model_config_patch=_MODEL_CONFIG_RESET)
        return True
    finally:
        store.coordination.release_compression_lock(session_id=session_id, holder=holder)


def _daily_hour(settings):
    # 0-23 is the local hour Home starts a fresh model context; anything else (e.g. -1) disables it.
    default = DEFAULT_CONFIG['sessions']['home_thread_daily_hour']
    configured = settings.get('home_thread_daily_hour', default) if isinstance(settings, dict) else default
    hour = None if configured is None else parse_config_int(configured, -1)
    return hour if hour is not None and 0 <= hour <= 23 else None


async def prepare_home_history(runner, entry, history, config=None):
    authority = active_authority(runner)
    if authority is None or not history:
        return history
    store = authority_persistence(authority)
    project_manager = await asyncio.to_thread(is_project_manager, store, entry.session_id)  # its project id
    job_chat = not project_manager and await asyncio.to_thread(job_of, store, entry.session_id) is not None
    if not project_manager and not job_chat and not await asyncio.to_thread(is_home, store, entry.session_id):
        return history
    if config is None:
        from gateway.run import _load_gateway_config
        config = await asyncio.to_thread(_load_gateway_config)
    default = DEFAULT_CONFIG['sessions']['home_thread_idle_seconds']
    settings = config.get('sessions')
    default_budget = DEFAULT_CONFIG['sessions']['coordinator_history_tokens']
    configured_budget = settings.get('coordinator_history_tokens') if isinstance(settings, dict) else None
    token_budget = max(0, parse_config_int(configured_budget, default_budget))
    if job_chat:
        token_budget = 0  # it does the work itself: only a cold chat rolls over, never one mid-fix
    history = _replay(history, project_manager, job_chat)
    configured = settings.get('home_thread_idle_seconds') if isinstance(settings, dict) else None
    gap = max(0, parse_config_int(configured, default))
    daily_hour = _daily_hour(settings)
    manager_handoff = is_truthy_value(
        settings.get('project_manager_handoff') if isinstance(settings, dict) else None,
        default=DEFAULT_CONFIG['sessions']['project_manager_handoff'])
    tz = None
    if daily_hour is not None or project_manager:
        from hermes_time import get_timezone
        tz = await asyncio.to_thread(get_timezone)

    async def publish(compacted):
        if not compacted:
            return history
        runner._evict_cached_agent(entry.session_key)
        for session_id, live in authority.sessions.items():
            if live.route == entry.session_key:
                live.event_stream.publish(session_id, {'transcript_changed': True}, event_type='session.updated')
                break
        updated = await runner.async_session_store.load_transcript(entry.session_id)
        return _replay(updated, project_manager, job_chat)

    try:
        return await tracked_write(authority, partial(
            compact_if_cold, store, entry.session_id, history, gap, daily_hour=daily_hour, tz=tz,
            token_budget=token_budget, project_manager=project_manager, job_chat=job_chat,
            manager_handoff=manager_handoff), publish)
    except (*STORE_FAILURES, *MUTATION_GUARD_REFUSALS) as exc:
        raise TranscriptReadError(entry.session_id) from exc
