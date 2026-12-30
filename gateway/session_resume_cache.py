"""Fingerprint-keyed resume projection and pre-encoded JSON fragment cache.

``PreparedRows`` already caches raw lineage reads while ``store.messages.display_fingerprint`` holds.
This module extends that exact same invalidation fence to the CPU-heavy work that runs after the
storage read: ``annotate_history_and_display``, ``display_projection`` (``_history_to_messages``),
``_todo_state_from_history``, ``_artifact_scan_row``, and ``json.dumps`` of the immutable
``messages`` / ``display_messages`` arrays.

All cached objects are strictly read-only snapshots valid only for the ``PreparedRows.fingerprint``
they were built from; any write, edit, rewind, or compaction moves the fingerprint and produces a
new ``PreparedRows`` instance.
"""

from __future__ import annotations

from collections import OrderedDict
import json
import threading
import uuid
from typing import Any, Optional

_PRE_ENCODED_MAX = 64
_PREPARED_HIST_MAX = 64

_pre_encoded_lock = threading.Lock()
# id(list_obj) -> (list_obj_ref, json_text); identity check prevents id() reuse collisions.
_pre_encoded_json: OrderedDict[int, tuple[object, str]] = OrderedDict()

_prepared_hist_lock = threading.Lock()
# id(history_tuple) -> (history_tuple_ref, PreparedRows)
_prepared_by_history: OrderedDict[int, tuple[object, Any]] = OrderedDict()


def register_pre_encoded_json(list_obj: Any, encoded: str) -> None:
    """Remember the exact compact JSON encoding of immutable *list_obj*."""
    if not isinstance(list_obj, list):
        return
    key = id(list_obj)
    with _pre_encoded_lock:
        _pre_encoded_json[key] = (list_obj, encoded)
        _pre_encoded_json.move_to_end(key)
        while len(_pre_encoded_json) > _PRE_ENCODED_MAX:
            _pre_encoded_json.popitem(last=False)


def lookup_pre_encoded_json(list_obj: Any) -> Optional[str]:
    """Return the pre-encoded JSON text for *list_obj* if its exact object identity is cached."""
    if not isinstance(list_obj, list):
        return None
    key = id(list_obj)
    with _pre_encoded_lock:
        entry = _pre_encoded_json.get(key)
        if entry is not None and entry[0] is list_obj:
            _pre_encoded_json.move_to_end(key)
            return entry[1]
    return None


def pre_encode_list(list_obj: list) -> str:
    """Return (and cache) ``json.dumps(list_obj, ensure_ascii=False, separators=(',', ':'))``."""
    hit = lookup_pre_encoded_json(list_obj)
    if hit is not None:
        return hit
    encoded = json.dumps(list_obj, ensure_ascii=False, separators=(",", ":"))
    register_pre_encoded_json(list_obj, encoded)
    return encoded


def register_prepared_history(history_obj: Any, prepared: Any) -> None:
    """Associate immutable *history_obj* (from ``local_history``) with its owning ``PreparedRows``."""
    if prepared is None or getattr(prepared, "fingerprint", None) is None:
        return
    key = id(history_obj)
    with _prepared_hist_lock:
        _prepared_by_history[key] = (history_obj, prepared)
        _prepared_by_history.move_to_end(key)
        while len(_prepared_by_history) > _PREPARED_HIST_MAX:
            _prepared_by_history.popitem(last=False)


def lookup_prepared_history(history_obj: Any) -> Any:
    """Return the ``PreparedRows`` that produced *history_obj*, else None."""
    key = id(history_obj)
    with _prepared_hist_lock:
        entry = _prepared_by_history.get(key)
        if entry is not None and entry[0] is history_obj:
            _prepared_by_history.move_to_end(key)
            return entry[1]
    return None


def splice_pre_encoded_frame(obj: dict) -> Optional[str]:
    """Fast-path JSON serialization for JSON-RPC replies carrying pre-encoded ``messages`` or
    ``display_messages`` arrays. Returns None if nothing is pre-encoded (caller falls back to
    plain ``json.dumps``). Output is bit-for-bit identical to ``json.dumps(obj, ensure_ascii=False,
    separators=(',', ':'))``."""
    if not isinstance(obj, dict):
        return None
    result = obj.get("result")
    if not isinstance(result, dict):
        return None
    raw_msgs = lookup_pre_encoded_json(result.get("messages"))
    raw_disp = lookup_pre_encoded_json(result.get("display_messages"))
    if raw_msgs is None and raw_disp is None:
        return None

    token = uuid.uuid4().hex
    replacements: list[tuple[str, str]] = []
    slim_result = dict(result)
    if raw_msgs is not None:
        sentinel = f"__HERMES_PRE_MSGS_{token}__"
        slim_result["messages"] = sentinel
        replacements.append((f'"{sentinel}"', raw_msgs))
    if raw_disp is not None:
        sentinel = f"__HERMES_PRE_DISP_{token}__"
        slim_result["display_messages"] = sentinel
        replacements.append((f'"{sentinel}"', raw_disp))

    shallow = {**obj, "result": slim_result}
    encoded = json.dumps(shallow, ensure_ascii=False, separators=(",", ":"))
    for quoted_sentinel, raw_json in replacements:
        if encoded.count(quoted_sentinel) != 1:
            return None
        encoded = encoded.replace(quoted_sentinel, raw_json, 1)
    return encoded


def _submissions_signature(saved: dict) -> tuple:
    if not saved:
        return ()
    return tuple(
        sorted(
            (str(k), row.get("sent_text"), row.get("original_text"), bool(row.get("enhanced")))
            for k, row in saved.items()
        )
    )


def project_resume_cached(
    authority: Any,
    session_id: str,
    history: Any,
    *,
    display_projection_wanted: bool,
    display_only: bool,
    prepared: Any = None,
) -> tuple[list, Optional[list], Any, Optional[list]]:
    """Return ``(annotated_history, shown_or_None, todo_state, slim_messages_or_None)``,
    reusing the projection cached on *prepared* while its storage fingerprint holds."""
    from gateway.session_assist import _apply_annotations, _lineage, _load_submissions
    from gateway.conclave import annotate
    from gateway.session_controls import _artifact_scan_row, display_projection, model_only
    from gateway.session_home import is_home
    from gateway.session_persistence import authority_persistence
    from tui_gateway.tool_progress import _todo_state_from_history

    if prepared is None:
        prepared = lookup_prepared_history(history)
    history_list = list(history) if not isinstance(history, list) else history
    lineage = _lineage(session_id, history_list)
    saved = _load_submissions(authority, lineage)
    subs_sig = _submissions_signature(saved)
    cache_key = (session_id, authority.profile_id, bool(display_projection_wanted), subs_sig)

    cache_dict = getattr(prepared, "projections", None) if prepared is not None else None
    cache_lock = getattr(prepared, "lock", None) if prepared is not None else None

    if cache_dict is not None and cache_lock is not None:
        with cache_lock:
            hit = cache_dict.get(cache_key)
        if hit is not None:
            annotated, shown, todo_state, slim_msgs = hit
            if display_only and slim_msgs is None:
                slim_msgs = [_artifact_scan_row(row) for row in annotated]
                pre_encode_list(slim_msgs)
                with cache_lock:
                    cache_dict[cache_key] = (annotated, shown, todo_state, slim_msgs)
            elif not display_only:
                pre_encode_list(annotated)
            return annotated, shown, todo_state, slim_msgs

    annotated = _apply_annotations(history_list, saved)
    if display_projection_wanted:
        stored = [row for row in annotated if not model_only(row)]
        store = authority_persistence(authority)
        projected = display_projection(
            annotate(store, stored) if is_home(store, session_id) else stored, authority.profile_id
        )
        shown_lineage = _lineage(session_id, projected)
        shown: Optional[list] = _apply_annotations(
            projected, saved if shown_lineage == lineage else _load_submissions(authority, shown_lineage)
        )
    else:
        shown = None
    todo_state = _todo_state_from_history(annotated)
    slim_msgs: Optional[list] = [_artifact_scan_row(row) for row in annotated] if display_only else None

    if cache_dict is not None and cache_lock is not None:
        # Pre-encode the immutable arrays so WS serialization splices them in ~0.3 ms.
        if slim_msgs is not None:
            pre_encode_list(slim_msgs)
        else:
            pre_encode_list(annotated)
        if shown is not None:
            pre_encode_list(shown)
        with cache_lock:
            cache_dict[cache_key] = (annotated, shown, todo_state, slim_msgs)

    return annotated, shown, todo_state, slim_msgs


def project_resume_compact_cached(
    authority: Any,
    session_id: str,
    history: Any,
    *,
    display_projection_wanted: bool,
    display_only: bool,
    compact_artifacts: bool = False,
    want_etags: bool = False,
    prepared: Any = None,
) -> tuple[list, Optional[list], Any, Optional[list], Optional[list], Optional[str], Optional[str]]:
    """Extended cached projection also memoizing compact-wire-v2 artifact rows and ETags
    under the same ``PreparedRows.fingerprint`` fence."""
    if prepared is None:
        prepared = lookup_prepared_history(history)
    annotated, shown, todo_state, slim_msgs = project_resume_cached(
        authority,
        session_id,
        history,
        display_projection_wanted=display_projection_wanted,
        display_only=display_only and not compact_artifacts,
        prepared=prepared,
    )
    if not want_etags and not compact_artifacts:
        return annotated, shown, todo_state, slim_msgs, None, None, None

    from gateway.session_wire_compact import compute_resume_compact_state

    cache_dict = getattr(prepared, "projections", None) if prepared is not None else None
    cache_lock = getattr(prepared, "lock", None) if prepared is not None else None
    v2_key = ("v2", session_id, authority.profile_id, bool(display_projection_wanted), bool(compact_artifacts), id(annotated), id(shown))

    if cache_dict is not None and cache_lock is not None:
        with cache_lock:
            hit = cache_dict.get(v2_key)
        if hit is not None:
            compact_msgs, cur_prefix, cur_etag = hit
            return annotated, shown, todo_state, slim_msgs, compact_msgs, cur_prefix, cur_etag

    compact_msgs, cur_prefix, cur_etag = compute_resume_compact_state(
        annotated,
        shown,
        todo_state,
        compact_artifacts=compact_artifacts,
        display_only=display_only,
    )
    if cache_dict is not None and cache_lock is not None:
        if compact_msgs is not None:
            pre_encode_list(compact_msgs)
        with cache_lock:
            cache_dict[v2_key] = (compact_msgs, cur_prefix, cur_etag)
    return annotated, shown, todo_state, slim_msgs, compact_msgs, cur_prefix, cur_etag


def warm_projection(authority: Any, session_id: str, prepared: Any) -> None:
    """Background read-ahead helper: pre-merge, pre-project, and pre-encode a chat's resume
    transcript so the user's next click hits memory end-to-end."""
    if prepared is None or getattr(prepared, "fingerprint", None) is None or not session_id:
        return
    from gateway.session_local_recovery import merged_prepared_history

    merged = merged_prepared_history(prepared)
    project_resume_compact_cached(
        authority,
        session_id,
        merged,
        display_projection_wanted=True,
        display_only=True,
        compact_artifacts=True,
        want_etags=True,
        prepared=prepared,
    )
