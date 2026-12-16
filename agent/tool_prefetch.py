"""Speculative read-only tool prefetch during LLM response streaming.

When a model streams multiple tool calls in a single turn (e.g., several ``read_file``,
``search_files``, or ``web_search`` calls), each call's arguments finish arriving well
before the full response completes. This module dispatches strictly pure, read-only,
zero-approval calls on a bounded daemon thread pool as soon as their arguments close
during the stream, overlapping tool I/O with remaining LLM token generation.

Safety invariants:
1. Only tools in :data:`PREFETCH_SAFE_TOOLS` are ever prefetched (no filesystem writes,
   no shell execution, no approval prompts, no skill-dedup or memory mutations).
2. Prefix-purity barrier: once any non-allowlisted tool call appears in a stream,
   prefetching stops for the rest of that stream so a prefetched read can never observe
   pre-mutation state from an earlier write/terminal call in the same batch.
3. Hooks & middleware: skipped whenever ``pre_tool_call``, ``on_tool_start``,
   or ``transform_tool_result`` plugin hooks or tool middleware are registered, or when
   the tool has an inline agent executor. ``post_tool_call`` observers (such as the
   built-in ``hermes-genui`` plugin) are suppressed during speculation and emitted once
   on harvest so abandoned streams never fire observer hooks.
4. Exact match on harvest: results are only consumed after canonical assistant-message
   persistence and validation pass, and only when ``(tool_name, args, task_id)`` match
   the prefetched invocation exactly. Stream drops, interrupts, retries, or persistence
   failures discard all pending prefetches with zero side effects.
"""

from __future__ import annotations

from collections import deque
from concurrent.futures import Future
import contextlib
import json
import logging
import threading
import time
from typing import Any, Optional

from agent.daemon_pool import DaemonThreadPoolExecutor
from agent.prompt_cache_scope import conversation_id
from agent.tool_dispatch_helpers import _context_pruned_argument_paths
from tools.context import propagate_context_to_thread

logger = logging.getLogger(__name__)

# Strictly pure read-only registry tools with no approval prompts or cross-call state mutations.
PREFETCH_SAFE_TOOLS: frozenset[str] = frozenset({
    "read_file",
    "search_files",
    "session_search",
    "skills_list",
    "web_extract",
    "web_search",
})

_MAX_PREFETCH_WORKERS = 4
_MAX_PREFETCH_PER_STREAM = 16


def _prefetch_disabled(agent: Any) -> bool:
    return bool(getattr(agent, "_tool_prefetch_disabled", False))


def _hooks_or_middleware_active() -> bool:
    try:
        from hermes_cli import plugins as plugin_mod

        if (
            plugin_mod.has_hook("pre_tool_call")
            or plugin_mod.has_hook("on_tool_start")
            or plugin_mod.has_hook("transform_tool_result")
            or plugin_mod.has_middleware("tool_request")
            or plugin_mod.has_middleware("tool_execution")
        ):
            return True
    except Exception:  # health: allow BLE001 -- fail closed if hook state is unreadable
        return True
    return False


def _canonical_args_key(args: dict[str, Any]) -> Optional[str]:
    try:
        return json.dumps(args, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    except (TypeError, ValueError):
        return None


def _resolve_task_id(agent: Any) -> str:
    return (
        getattr(agent, "_current_task_id", None)
        or getattr(agent, "session_id", None)
        or "default"
    )


class ToolPrefetcher:
    """Per-stream speculative read-only tool prefetch coordinator."""

    def __init__(self, agent: Any, task_id: str) -> None:
        self._agent = agent
        self._task_id = task_id
        self._lock = threading.Lock()
        self._poisoned = False
        self._closed = False
        self._submitted = 0
        self._executor: Optional[DaemonThreadPoolExecutor] = None
        self._pending: dict[tuple[str, str], deque[Future]] = {}

    def on_tool_call_ready(
        self, name: str, raw_args: Any, call_id: str = ""
    ) -> bool:
        """Called during streaming as soon as one tool call's name and arguments are complete."""
        if not name or not isinstance(name, str):
            return False
        agent = self._agent
        if getattr(agent, "_interrupt_requested", False):
            return False
        if name not in PREFETCH_SAFE_TOOLS:
            with self._lock:
                self._poisoned = True
            return False

        with self._lock:
            if self._poisoned or self._closed or self._submitted >= _MAX_PREFETCH_PER_STREAM:
                return False

        valid_names = getattr(agent, "valid_tool_names", None)
        if valid_names is not None and name not in valid_names:
            return False

        from agent.inline_tool_executors import resolve_invoke_tool_executor

        if resolve_invoke_tool_executor(agent, name) is not None:
            return False

        if isinstance(raw_args, dict):
            parsed = raw_args
        elif isinstance(raw_args, str):
            text = raw_args.strip()
            if not text:
                parsed = {}
            else:
                try:
                    parsed = json.loads(text)
                except (ValueError, TypeError):
                    return False
        else:
            return False

        if not isinstance(parsed, dict):
            return False
        if _context_pruned_argument_paths(name, parsed):
            return False

        args_key = _canonical_args_key(parsed)
        if args_key is None:
            return False

        # Snapshot args and dispatch metadata for the worker thread.
        args_copy = json.loads(args_key)
        task_id = self._task_id
        session_id = getattr(agent, "session_id", None) or ""
        conv_id = conversation_id(agent)
        turn_id = getattr(agent, "_current_turn_id", "") or ""
        api_request_id = getattr(agent, "_current_api_request_id", "") or ""
        enabled_tools = list(valid_names) if valid_names else None
        enabled_toolsets = getattr(agent, "enabled_toolsets", None)
        disabled_toolsets = getattr(agent, "disabled_toolsets", None)

        def _run_prefetched() -> tuple[Any, int]:
            from tools import calls as call_path

            t0 = time.monotonic()
            with call_path.suppress_post_tool_call_hook():
                res = call_path.handle_function_call(
                    name,
                    args_copy,
                    task_id,
                    tool_call_id=call_id or None,
                    session_id=session_id,
                    conversation_id=conv_id,
                    turn_id=turn_id,
                    api_request_id=api_request_id,
                    enabled_tools=enabled_tools,
                    skip_pre_tool_call_hook=True,
                    skip_tool_request_middleware=True,
                    skip_tool_execution_middleware=True,
                    enabled_toolsets=enabled_toolsets,
                    disabled_toolsets=disabled_toolsets,
                )
            return res, int((time.monotonic() - t0) * 1000)

        with self._lock:
            if self._poisoned or self._closed or self._submitted >= _MAX_PREFETCH_PER_STREAM:
                return False
            if self._executor is None:
                self._executor = DaemonThreadPoolExecutor(
                    max_workers=_MAX_PREFETCH_WORKERS,
                    thread_name_prefix="hermes-tool-prefetch",
                )
            try:
                future = self._executor.submit(propagate_context_to_thread(_run_prefetched))
            except RuntimeError:
                return False
            self._pending.setdefault((name, args_key), deque()).append(future)
            self._submitted += 1
        return True

    def take_with_duration(
        self, name: str, args: dict[str, Any], *, task_id: str
    ) -> tuple[bool, Any, int]:
        """Harvest a matching prefetched call and its duration_ms, waiting if still in flight."""
        if name not in PREFETCH_SAFE_TOOLS or task_id != self._task_id or not isinstance(args, dict):
            return False, None, 0
        args_key = _canonical_args_key(args)
        if args_key is None:
            return False, None, 0
        with self._lock:
            bucket = self._pending.get((name, args_key))
            if not bucket:
                return False, None, 0
            future = bucket.popleft()
            if not bucket:
                self._pending.pop((name, args_key), None)
        res, duration_ms = future.result()
        return True, res, duration_ms

    def take(self, name: str, args: dict[str, Any], *, task_id: str) -> tuple[bool, Any]:
        """Harvest a matching prefetched call, waiting if it is still in flight."""
        hit, res, _duration_ms = self.take_with_duration(name, args, task_id=task_id)
        return hit, res

    def clear(self) -> None:
        """Cancel unstarted prefetches and release the bounded worker pool."""
        with self._lock:
            self._closed = True
            buckets = list(self._pending.values())
            self._pending.clear()
            executor = self._executor
            self._executor = None
        for bucket in buckets:
            for fut in bucket:
                with contextlib.suppress(Exception):
                    fut.cancel()
        if executor is not None:
            with contextlib.suppress(Exception):
                executor.shutdown(wait=False, cancel_futures=True)


def begin_stream_prefetch(agent: Any) -> Optional[ToolPrefetcher]:
    """Reset any prior prefetch state and return a fresh :class:`ToolPrefetcher` when eligible."""
    clear_tool_prefetch(agent)
    if agent is None or _prefetch_disabled(agent) or _hooks_or_middleware_active():
        return None
    prefetcher = ToolPrefetcher(agent, _resolve_task_id(agent))
    agent._tool_prefetch = prefetcher
    return prefetcher


def take_prefetched_tool_result(
    agent: Any, function_name: str, function_args: dict[str, Any], effective_task_id: str
) -> tuple[bool, Any]:
    """Return ``(True, result)`` if a speculative prefetch exists for this exact call, else ``(False, None)``."""
    prefetcher = getattr(agent, "_tool_prefetch", None)
    if prefetcher is None:
        return False, None
    return prefetcher.take(function_name, function_args, task_id=effective_task_id)


def clear_tool_prefetch(agent: Any) -> None:
    """Discard any pending prefetches attached to *agent*."""
    prefetcher = getattr(agent, "_tool_prefetch", None)
    if prefetcher is None:
        return
    agent._tool_prefetch = None
    prefetcher.clear()


def feed_chat_prefetch(prefetcher: Optional[ToolPrefetcher], tool_calls: Any) -> None:
    """Forward any newly closed tool-call slots from a chat-completions accumulator."""
    if prefetcher is None:
        return
    for call_id, ready_name, ready_args in tool_calls.pop_completed_calls():
        prefetcher.on_tool_call_ready(ready_name, ready_args, call_id)


class AnthropicPrefetchTracker:
    """Tracks Anthropic ``tool_use`` streaming blocks and submits them on ``content_block_stop``."""

    def __init__(self, prefetcher: Optional[ToolPrefetcher]) -> None:
        self._prefetcher = prefetcher
        self._blocks: dict[int, tuple[str, str, list[str]]] = {}

    def observe(self, event: Any) -> None:
        if self._prefetcher is None:
            return
        event_type = getattr(event, "type", None)
        idx = getattr(event, "index", 0)
        if event_type == "content_block_start":
            block = getattr(event, "content_block", None)
            block_name = getattr(block, "name", None) if block else None
            if block and getattr(block, "type", None) == "tool_use" and block_name:
                block_id = str(getattr(block, "id", "") or "")
                initial = getattr(block, "input", None)
                parts = [json.dumps(initial)] if isinstance(initial, dict) and initial else []
                self._blocks[idx] = (block_id, block_name, parts)
        elif event_type == "content_block_delta":
            delta = getattr(event, "delta", None)
            if delta and getattr(delta, "type", None) == "input_json_delta":
                partial_json = getattr(delta, "partial_json", None)
                blk = self._blocks.get(idx)
                if blk is not None and isinstance(partial_json, str):
                    blk[2].append(partial_json)
        elif event_type == "content_block_stop":
            done_blk = self._blocks.pop(idx, None)
            if done_blk is not None:
                blk_id, blk_name, blk_parts = done_blk
                self._prefetcher.on_tool_call_ready(blk_name, "".join(blk_parts), blk_id)


def dispatch_registry_tool(
    agent: Any,
    function_name: str,
    next_args: dict[str, Any],
    effective_task_id: str,
    *,
    suppress_post_hook: bool = False,
    **dispatch_kwargs: Any,
) -> Any:
    """Harvest a matching streaming prefetch or dispatch ``tools.calls.handle_function_call``."""
    from tools import calls as call_path

    prefetcher = getattr(agent, "_tool_prefetch", None)
    if prefetcher is not None:
        prefetch_hit, prefetched_result, duration_ms = prefetcher.take_with_duration(
            function_name, next_args, task_id=effective_task_id
        )
        if prefetch_hit:
            if not suppress_post_hook:
                call_path._emit_post_tool_call_hook(
                    function_name=function_name,
                    function_args=next_args,
                    result=prefetched_result,
                    task_id=effective_task_id,
                    session_id=dispatch_kwargs.get("session_id"),
                    tool_call_id=dispatch_kwargs.get("tool_call_id"),
                    turn_id=dispatch_kwargs.get("turn_id"),
                    api_request_id=dispatch_kwargs.get("api_request_id"),
                    conversation_id=dispatch_kwargs.get("conversation_id"),
                    duration_ms=duration_ms,
                    middleware_trace=dispatch_kwargs.get("tool_request_middleware_trace"),
                )
            return prefetched_result

    if suppress_post_hook:
        with call_path.suppress_post_tool_call_hook():
            return call_path.handle_function_call(
                function_name, next_args, effective_task_id, **dispatch_kwargs
            )
    return call_path.handle_function_call(
        function_name, next_args, effective_task_id, **dispatch_kwargs
    )
