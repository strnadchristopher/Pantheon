"""skill_view repeat-view dedup registry: per-task cache of (resolved skill name, file_path) ->
digest of the skill_view result served. A repeat view whose result is byte-identical returns a short
stub — the earlier tool result already carries the content verbatim. Content digests need no file
timestamps, so a same-size rewrite in one coarse mtime tick (or on a host whose clock disagrees with
the filesystem's) is never mistaken for "unchanged". Cleared via ``reset_skill_view_dedup()`` on
context compression AND on a committed proactive tool-result prune, because both replace the
original content with a one-line marker. Each entry also keeps the tool call that served it, so a
view the model received as anything but that whole result (a spill preview, a guardrail reference
stub) is released by that call (``release_replaced_skill_view``); a notice appended after the whole
result keeps it.
"""

import hashlib
import json
import threading

from session_rules.turns import is_compaction_summary_message
from tools.skill_provenance import is_background_review

_skill_view_tracker: dict[str, dict[tuple, tuple[str, str, int]]] = {}
_skill_view_tracker_lock = threading.Lock()
_SKILL_VIEW_DEDUP_CAP = 200

_SKILL_VIEW_DEDUP_MESSAGE = (
    "Skill content unchanged since it was loaded earlier in this "
    "conversation — refer to the earlier skill_view result; it is still "
    "current and complete. (Re-issued after context compression, this "
    "returns the full content again.)")


def _digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def dedup_skill_view(task_id, name, file_path, payload: dict, result: str) -> str | None:
    """The "unchanged" stub when this task was already served exactly ``result`` for this skill
    file; otherwise record ``result``'s digest and return None (serve the full result)."""
    # Never dedup setup-needed views: readiness depends on config/env state that
    # changes without the file changing; the model must see the refreshed status.
    if (not task_id or payload.get("setup_needed")
            or payload.get("readiness_status") == "setup_needed"):
        return None
    from approval.context import _approval_tool_call_id

    resolved = str(payload.get("name") or name)
    key = (resolved, file_path or "")
    digest = _digest(result)
    with _skill_view_tracker_lock:
        cache = _skill_view_tracker.setdefault(str(task_id), {})
        if (entry := cache.get(key)) and entry[0] == digest:
            return json.dumps({
                "success": True, "status": "unchanged", "name": resolved,
                "file": file_path or "SKILL.md", "dedup": True, "content_returned": False,
                "message": _SKILL_VIEW_DEDUP_MESSAGE}, ensure_ascii=False)
        cache.pop(key, None)  # re-insert at the end: FIFO eviction keeps the recently served
        cache[key] = (digest, _approval_tool_call_id.get(), len(result))
        while len(cache) > _SKILL_VIEW_DEDUP_CAP:  # FIFO eviction
            del cache[next(iter(cache))]
    return None


def release_replaced_skill_view(task_id, tool_call_id, delivered) -> None:
    """Forget the view ``tool_call_id`` recorded unless ``delivered`` starts with that whole result: a
    spill preview or a reference stub in its place leaves the model without the content a later stub
    would point at, while a guardrail notice appended after it does not."""
    if not tool_call_id:
        return
    with _skill_view_tracker_lock:
        cache = _skill_view_tracker.get(str(task_id)) or {}
        key = next((key for key, (_, call_id, _) in cache.items() if call_id == tool_call_id), None)
        if key is None:
            return
        digest, _, length = cache[key]
        if not isinstance(delivered, str) or _digest(delivered[:length]) != digest:
            del cache[key]


def release_replaced_skill_views(task_id, batch: list[dict], contents_before: list) -> None:
    """``release_replaced_skill_view`` for each row of a batch whose content the turn budget replaced."""
    for message, before in zip(batch, contents_before):
        if message.get("content") is not before:
            release_replaced_skill_view(task_id, message.get("tool_call_id"), message.get("content"))


def _has_native_checkpoint(msg: dict) -> bool:
    """Any ``compaction`` item in the Codex sidecar: a superset of
    ``agent.native_compaction.has_compaction_checkpoint``, so doubt means a boundary."""
    items = msg.get("codex_reasoning_items")
    if isinstance(items, str):  # an undecoded sidecar
        return '"compaction"' in items
    return isinstance(items, list) and any(isinstance(i, dict) and i.get("type") == "compaction" for i in items)


def seed_skill_view_dedup_from_messages(task_id: str | None, messages: list | None) -> int:
    """Seed the per-task skill_view dedup cache from active uncompacted history on resume.

    A stub is only correct while the full result is still in what the model is sent, so only
    messages after the last content-loss boundary are considered: a ``_compressed_summary``
    row, or a native (Codex/Responses) compaction checkpoint, after which the next request
    drops every earlier item. Only verbatim JSON ``skill_view`` results (not spilled previews,
    pruned stubs, dedup stubs, or ``setup_needed`` responses) are seeded; a later prune or
    compaction resets the cache as it does for live views. The background-review fork never
    seeds (its views never dedup either, see ``skills_tool._skill_view_with_bump``). Existing
    entries for the same key are preserved. Returns the number of entries seeded.
    """
    if not task_id or not messages or is_background_review():
        return 0
    start = 0
    for idx, msg in enumerate(messages):
        # is_compaction_summary_message also matches by content: the key does not survive every load.
        if isinstance(msg, dict) and (is_compaction_summary_message(msg) or _has_native_checkpoint(msg)):
            start = idx + 1
    decoder = json.JSONDecoder()
    entries: list[tuple[tuple[str, str], str, str, int]] = []
    for msg in messages[start:]:
        if not isinstance(msg, dict) or msg.get("role") != "tool":
            continue
        if (msg.get("tool_name") or msg.get("name")) != "skill_view":
            continue
        raw = msg.get("content")
        if not isinstance(raw, str) or not raw.startswith("{"):
            continue
        try:
            payload, end_idx = decoder.raw_decode(raw)
        except ValueError:
            continue
        if (
            not isinstance(payload, dict)
            or payload.get("success") is not True
            or payload.get("dedup")
            or payload.get("setup_needed")
            or payload.get("readiness_status") == "setup_needed"
            or payload.get("content_returned") is False
        ):
            continue
        resolved = payload.get("name")
        if not isinstance(resolved, str) or not resolved:
            continue
        if not isinstance(payload.get("content"), str) or not payload["content"]:
            continue
        file_field = payload.get("file")
        file_path = file_field if isinstance(file_field, str) and file_field != "SKILL.md" else ""
        served = raw[:end_idx]
        entries.append(((resolved, file_path), _digest(served), str(msg.get("tool_call_id") or ""), len(served)))
    if not entries:
        return 0
    seeded = 0
    with _skill_view_tracker_lock:
        cache = _skill_view_tracker.setdefault(str(task_id), {})
        for key, digest, call_id, length in entries:
            if key not in cache:
                cache[key] = (digest, call_id, length)
                seeded += 1
        while len(cache) > _SKILL_VIEW_DEDUP_CAP:
            del cache[next(iter(cache))]
    return seeded


def reset_skill_view_dedup(task_id: str | None = None) -> None:
    """Clear the dedup cache (all tasks when task_id is None); called on context compression."""
    with _skill_view_tracker_lock:
        if task_id is None:
            _skill_view_tracker.clear()
        else:
            _skill_view_tracker.pop(str(task_id), None)
