"""A long chat whose prompt cache went cold is compacted before the next message goes out.

A follow-up on a chat nobody touched for longer than its cache lasted (5 minutes or an hour,
whichever tier it used) re-sends the whole context at full price: nothing it carries is cached any
more. The ratio threshold never notices on a large window (half of 1M is never reached, and the
150k prompt cap still lets 149k go out cold), and the cache-edge compactor only runs for a chat that
still has a live, keep-alive warmed agent. So the send itself decides: when the cache is certainly
cold (or the route or seat changed, which is the same thing for the cache) and the request would
carry more than ``compression.cold_compact_tokens`` (absolute, default 100k), the chat is compacted
first, on the compression route. A warm chat is sent as it is: compaction is the intentional cache
break, never a needless one.

If compaction fails it is tried once more; if that fails too, the message is held instead of being
sent huge: the turn ends with ``failure_reason="cold_compaction_held"`` and the client offers
"Send anyway" or "Try compacting again" (``prompt.retry_with`` with ``cold_compaction``), which
records a one-shot choice here for the resent message. Cron and delegated runs keep their behaviour.
"""
from __future__ import annotations

import logging
import time
from dataclasses import dataclass
from pathlib import Path
from threading import Lock
from typing import Any, Optional

logger = logging.getLogger(__name__)

DEFAULT_TOKENS = 100_000
#: A send with no cache reading at all counts as cold once the shortest tier (5 minutes) has passed.
_SHORTEST_TTL_S = 300
#: How long a "Send anyway" / "Try compacting again" choice waits for its resent message.
_CHOICE_TTL_S = 600
HELD_REASON = "cold_compaction_held"
COMPACTED_KEY = "compacted_before"
SEND, COMPACT = "send", "compact"
_LOCK = Lock()


@dataclass(frozen=True)
class Hold:
    tokens: int


# ── the one-shot choice a held message is resent with ─────────────────────────────────────────


def _choices_path() -> Path:
    from hermes_constants import get_hermes_home
    return Path(get_hermes_home()) / "compaction" / "cold_send_choices.json"


def record_choice(session_id: str, choice: str, *, now: Optional[float] = None) -> None:
    """Remember the user's answer to a held message for its resend (``send`` or ``compact``)."""
    from utils.files import atomic_json_write, read_json_or_empty
    if choice not in (SEND, COMPACT) or not session_id:
        return
    now = time.time() if now is None else now
    with _LOCK:
        path = _choices_path()
        data = {sid: row for sid, row in read_json_or_empty(path).items()
                if isinstance(row, dict) and float(row.get("until") or 0) > now}
        data[session_id] = {"choice": choice, "until": now + _CHOICE_TTL_S}
        path.parent.mkdir(parents=True, exist_ok=True)
        atomic_json_write(path, data)


def take_choice(session_id: str, *, now: Optional[float] = None) -> Optional[str]:
    """The pending choice for ``session_id``, consumed; None when there is none."""
    from utils.files import atomic_json_write, read_json_or_empty
    if not session_id:
        return None
    now = time.time() if now is None else now
    try:
        with _LOCK:
            path = _choices_path()
            data = read_json_or_empty(path)
            row = data.pop(session_id, None)
            if row is None:
                return None
            atomic_json_write(path, data)
    except OSError:
        logger.debug("cold-send choice unreadable for %s", session_id, exc_info=True)
        return None
    if not isinstance(row, dict) or float(row.get("until") or 0) <= now:
        return None
    return row.get("choice") if row.get("choice") in (SEND, COMPACT) else None


# ── when a send is cold and large ──────────────────────────────────────────────────────────────


def _floor(agent: Any) -> int:
    value = getattr(agent, "compression_cold_compact_tokens", DEFAULT_TOKENS)
    return value if isinstance(value, int) and not isinstance(value, bool) and value > 0 else 0


def cache_cold_for_send(agent: Any, messages: list, current_turn_user_idx: int, *,
                        now: Optional[float] = None) -> bool:
    """Whether the next request re-sends this chat's prefix uncached."""
    from agent.prompt_cache_clock import ASSUMED, DECLARED, PROVEN, cache_certainly_cold, cache_window, prompt_cache_is_cold
    from agent.turn_context_compaction import idle_reference_timestamp
    now = time.time() if now is None else now
    if prompt_cache_is_cold(agent, now=now):
        return True  # past a proven or declared end, or the route (or seat) moved since the last reply
    window = cache_window(agent)
    if window is not None and window.confidence in (PROVEN, DECLARED, ASSUMED):
        return cache_certainly_cold(window, now=now)
    # Nothing readable says how long the cache lives: treat the shortest tier as its life.
    last = idle_reference_timestamp(messages, current_turn_user_idx)
    return last is not None and now - last >= _SHORTEST_TTL_S


def _eligible(agent: Any) -> bool:
    from agent.prompt_cache_lifecycle.edge import human_paced
    return (bool(getattr(agent, "compression_enabled", False)) and _floor(agent) > 0
            and getattr(agent, "api_mode", None) != "codex_app_server" and human_paced(agent))


def _due_tokens(agent: Any, messages: list, system_prompt: str) -> int:
    from agent import turn_context as _tc
    return int(_tc._preflight_request_tokens(agent, messages, system_prompt))


def _grown_since_last(agent: Any, tokens: int, floor: int) -> bool:
    """A chat that stays large after compacting (a big system prompt, a pinned head) must gain a quarter
    floor of new content before a cold send compacts it again, or every cold send would re-summarise."""
    last = getattr(getattr(agent, "context_compressor", None), "last_compression_rough_tokens", 0)
    if not isinstance(last, int) or isinstance(last, bool) or last <= 0:
        return True
    return tokens > last + floor // 4


def run(agent: Any, out: Any, system_message: Optional[str], user_message: Any, effective_task_id: str) -> None:
    """The cold-send pass of ``run_turn_start_compaction``: compact, or hold the message (``out.held``)."""
    agent._cold_compaction_hold = None
    messages = out.messages
    if not messages or not _eligible(agent):
        return
    choice = take_choice(str(getattr(agent, "session_id", "") or ""))
    if choice == SEND:
        logger.info("cold send: the user chose to send session %s uncompacted", getattr(agent, "session_id", None))
        return
    floor = _floor(agent)
    if choice != COMPACT and not cache_cold_for_send(agent, messages, out.current_turn_user_idx):
        return
    tokens = _due_tokens(agent, messages, out.active_system_prompt or "")
    if tokens <= floor or (choice != COMPACT and not _grown_since_last(agent, tokens, floor)):
        return
    logger.info("cold send: ~%s tokens > %s with a cold cache; compacting first (session %s)",
                f"{tokens:,}", f"{floor:,}", getattr(agent, "session_id", None))
    for attempt in range(2):
        try:
            compacted, prompt = agent._compress_context(
                messages, system_message, approx_tokens=tokens, task_id=effective_task_id, trigger="cache_expiry",
                force=choice == COMPACT and attempt == 0, bypass_cooldown=attempt > 0)
        except Exception:  # health: allow BLE001 -- a failed summary holds the message below, never sends it huge
            logger.warning("cold send: compaction attempt %d failed", attempt + 1, exc_info=True)
            continue
        if compacted is not messages:
            _adopt(agent, out, compacted, prompt, user_message, tokens)
            return
    agent._cold_compaction_hold = Hold(tokens)
    out.held = Hold(tokens)


def _adopt(agent: Any, out: Any, compacted: list, prompt: Any, user_message: Any, before: int) -> None:
    from agent.conversation_compression import conversation_history_after_compression
    from agent.turn_context_compaction import _reanchor
    out.messages, out.active_system_prompt = compacted, prompt
    out.conversation_history = conversation_history_after_compression(agent, compacted, out.conversation_history)
    out.current_turn_user_idx = _reanchor(agent, compacted, user_message)
    after = _due_tokens(agent, compacted, prompt or "")
    _mark(agent, compacted, out.current_turn_user_idx, before, after)


def _mark(agent: Any, messages: list, idx: int, before: int, after: int) -> None:
    """``Compacted: 412k → 38k tokens`` on the message that triggered it: display metadata on its row,
    never in the model's context, so it survives a reload and marks where the compaction happened."""
    if not (0 <= idx < len(messages)) or not isinstance(messages[idx], dict):
        return
    row = messages[idx]
    flag = {COMPACTED_KEY: {"from": int(before), "to": int(after)}}
    metadata = row.get("display_metadata")
    row["display_metadata"] = {**(metadata if isinstance(metadata, dict) else {}), **flag}
    row_id = row.get("_row_id")
    # A row written at submit is patched in place. The write also clears its replay sidecar, so a row
    # that carries one keeps the marker in this turn's copy only (its replayed prefix must not move).
    if getattr(agent, "_session_db", None) is None or not isinstance(row_id, int) or row.get("api_content"):
        return
    try:
        from agent.agent_init_session import agent_interface
        from session_rules.turns import _durable_content
        store = agent_interface(agent)
        session_id = row.get("_submit_row_session_id") or agent.session_id
        content = getattr(agent, "_persist_user_message_override", None) or _durable_content(row.get("content"))
        if store is not None:
            store.messages.set_user_message_content(session_id, row_id, content, display_metadata=flag)
        else:
            agent._session_db.set_user_message_content(session_id, row_id, content, flag)
    except Exception:  # health: allow BLE001 -- the marker is display only
        logger.warning("cold send: marker write failed for session=%s", getattr(agent, "session_id", None),
                       exc_info=True)


def held_sentence(hold: Hold) -> str:
    from agent.turn_failure_kind import sentence_for
    return sentence_for("compaction_held", {"tokens": hold.tokens})
