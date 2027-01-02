"""Compact wire-protocol v2 helpers: artifact-minimal resume rows, conditional/delta
``session.resume`` replies, and batched conditional ``session.poll_activity``."""

from __future__ import annotations

import asyncio
import hashlib
import json
import logging
import time
from typing import Any

from gateway.session_contract import SessionRef
from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)

_DELIVERABLE_TOOL_NAMES = frozenset({"deliverable", "tool_call"})
_MAX_POLL_SESSIONS = 32
_MAX_POLL_GIT_PATHS = 16
#: Every open client asks for the same few repositories every 3 s, and one answer is several git processes.
_GIT_STATUS_TTL = 10
_git_status: dict[str, tuple[float, Any]] = {}


def wire_etag(payload: Any) -> str:
    """Short deterministic ETag for conditional RPC reads (``if_none_match``)."""
    encoded = json.dumps(
        payload, ensure_ascii=False, separators=(",", ":"), sort_keys=True
    ).encode("utf-8", "surrogatepass")
    return hashlib.sha256(encoded).hexdigest()[:16]


def _reject_json_constant(name: str) -> None:
    raise ValueError(name)  # serde_json rejects NaN/Infinity: never call such a result a JSON object


def artifact_scan_text(text: str) -> str:
    """What the GPUI artifact scan (``right_sidebar::collect_artifacts``) reads from a tool result:
    whether it is a JSON object with ``"ok": false`` (a failed deliverable) and its ``MEDIA:`` lines.
    Lines are split on LF only and kept on a substring match, a superset of the client's trimmed-prefix test."""
    try:
        parsed = json.loads(text, parse_constant=_reject_json_constant)
    except ValueError:
        parsed = None
    if isinstance(parsed, dict) and parsed.get("ok") is False:
        return '{"ok":false}'
    if "MEDIA:" not in text:
        return ""
    return "\n".join(line for line in text.split("\n") if "MEDIA:" in line)


def _is_deliverable_call(call: Any) -> bool:
    if not isinstance(call, dict):
        return False
    if call.get("isError") is True:
        return False
    res = call.get("result")
    if isinstance(res, dict) and res.get("ok") is False:
        return False
    fn = call.get("function") if isinstance(call.get("function"), dict) else call
    name = fn.get("name") or fn.get("toolName")
    return name in _DELIVERABLE_TOOL_NAMES


def _row_text(row: dict[str, Any]) -> str:
    content = row.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts: list[str] = []
        for item in content:
            if isinstance(item, dict) and item.get("type") == "text":
                t = item.get("text")
                if isinstance(t, str):
                    parts.append(t)
        if parts:
            return "\n".join(parts)
    text = row.get("text")
    return text if isinstance(text, str) else ""


def _text_may_have_artifact(text: str) -> bool:
    """Conservative superset of everything ``right_sidebar::collect_artifacts`` extracts from
    assistant text: fenced or indented code blocks, markdown links/images/autolinks, or ``MEDIA:`` lines."""
    if not text:
        return False
    return (
        "```" in text
        or "~~~" in text
        or "](" in text
        or "]:" in text
        or "<" in text
        or "MEDIA:" in text
        or "    " in text
        or "\t" in text
    )


def _slim_tool_row(row: dict[str, Any]) -> dict[str, Any]:
    raw_content = row.get("content")
    raw_text = row.get("text")
    source = raw_content if isinstance(raw_content, str) else (raw_text if isinstance(raw_text, str) else "")
    slim_text = artifact_scan_text(source)
    if not slim_text:
        return {"role": ""}
    out: dict[str, Any] = {"role": "tool", "content": slim_text}
    if slim_text == '{"ok":false}' and row.get("tool_call_id"):
        out["tool_call_id"] = row["tool_call_id"]
    return out


def _slim_assistant_row(
    row: dict[str, Any], display_text_index: dict[str, int] | None = None
) -> dict[str, Any]:
    raw_calls = row.get("tool_calls")
    deliverable_calls = [c for c in raw_calls if _is_deliverable_call(c)] if isinstance(raw_calls, list) else []
    raw_content = row.get("content")
    deliverable_parts: list[Any] = []
    if isinstance(raw_content, list):
        deliverable_parts = [
            p for p in raw_content
            if isinstance(p, dict) and p.get("type") == "tool-call" and _is_deliverable_call(p)
        ]
    text = _row_text(row)
    keep_text = _text_may_have_artifact(text)
    if not deliverable_calls and not deliverable_parts and not keep_text:
        return {"role": ""}
    out: dict[str, Any] = {"role": "assistant"}
    if deliverable_calls:
        out["tool_calls"] = deliverable_calls
    if deliverable_parts:
        out["content"] = raw_content if keep_text else deliverable_parts
    elif keep_text:
        if display_text_index is not None and text in display_text_index:
            out["display_ref"] = display_text_index[text]
        else:
            out["content"] = text
    return out


def artifact_scan_row(row: Any) -> Any:
    """``compact-wire-v1`` row filter: *row* with its tool-result text reduced to
    :func:`artifact_scan_text`; every other row unchanged."""
    if not isinstance(row, dict) or row.get("role") != "tool":
        return row
    slim = dict(row)
    for key in ("content", "text"):
        if isinstance(row.get(key), str):
            slim[key] = artifact_scan_text(row[key])
    return slim


def compact_artifact_scan_row(
    row: Any, *, display_text_index: dict[str, int] | None = None
) -> Any:
    """``compact-wire-v2`` row filter: reduce *row* to the minimal fields
    ``right_sidebar::collect_artifacts_with_display`` and ``HydratedSnapshot`` digest filtering
    read, preserving array indices for ``code:{index}:{block}``."""
    if not isinstance(row, dict):
        return {"role": ""}
    if row.get("display_kind") == "home_thread_boundary":
        return {"role": "", "display_kind": "home_thread_boundary"}
    role = row.get("role")
    if role == "tool":
        return _slim_tool_row(row)
    if role == "assistant":
        return _slim_assistant_row(row, display_text_index=display_text_index)
    return {"role": ""}


def _build_display_text_index(shown: list[Any] | None) -> dict[str, int]:
    """Map assistant display-row text -> index in *shown* so ``compact_artifacts`` rows can
    reference text already carried in ``display_messages`` without duplicating it over the wire."""
    if not shown:
        return {}
    index: dict[str, int] = {}
    for idx, row in enumerate(shown):
        if isinstance(row, dict) and row.get("role") == "assistant":
            text = _row_text(row)
            if text and text not in index:
                index[text] = idx
    return index


def _prefix_etag(history: list[Any], shown: list[Any] | None) -> str:
    return wire_etag((history, shown))


def _tail_fails_earlier_deliverable(tail: list[Any]) -> bool:
    """True if a failed tool result in *tail* references a tool_call_id not declared in *tail*."""
    tail_call_ids: set[str] = set()
    failed_ids: list[str] = []
    for row in tail:
        if not isinstance(row, dict):
            continue
        role = row.get("role")
        if role == "assistant":
            for call in row.get("tool_calls") or ():
                if isinstance(call, dict) and isinstance(call.get("id"), str):
                    tail_call_ids.add(call["id"])
        elif role == "tool":
            tid = row.get("tool_call_id")
            if isinstance(tid, str) and tid:
                src = row.get("content") if isinstance(row.get("content"), str) else (
                    row.get("text") if isinstance(row.get("text"), str) else ""
                )
                if artifact_scan_text(src) == '{"ok":false}':
                    failed_ids.append(tid)
    return any(fid not in tail_call_ids for fid in failed_ids)


def parse_resume_delta_params(
    params: dict[str, Any],
) -> tuple[str | None, int | None, int | None, str | None, bool]:
    """Validate optional conditional/delta resume params (``compact-wire-v2``)."""
    inm = params.get("if_none_match")
    after_msg = params.get("after_message_count")
    after_disp = params.get("after_display_count")
    prefix = params.get("prefix_etag")
    compact_artifacts = params.get("compact_artifacts", False)
    if inm is not None and not isinstance(inm, str):
        raise AuthorityRefusal("invalid_params", field="if_none_match")
    if after_msg is not None and (type(after_msg) is not int or after_msg < 0):
        raise AuthorityRefusal("invalid_params", field="after_message_count")
    if after_disp is not None and (type(after_disp) is not int or after_disp < 0):
        raise AuthorityRefusal("invalid_params", field="after_display_count")
    if prefix is not None and not isinstance(prefix, str):
        raise AuthorityRefusal("invalid_params", field="prefix_etag")
    if type(compact_artifacts) is not bool:
        raise AuthorityRefusal("invalid_params", field="compact_artifacts")
    return inm, after_msg, after_disp, prefix, compact_artifacts


def _can_emit_delta(
    *,
    history: list[Any],
    shown: list[Any] | None,
    after_message_count: int | None,
    after_display_count: int | None,
    prefix_etag: str | None,
) -> bool:
    if not (prefix_etag and shown is not None and after_message_count is not None and after_display_count is not None):
        return False
    if not (0 < after_message_count <= len(history) and 0 <= after_display_count <= len(shown)):
        return False
    if after_message_count == len(history) and after_display_count == len(shown):
        return False
    if _prefix_etag(history[:after_message_count], shown[:after_display_count]) != prefix_etag:
        return False
    return not _tail_fails_earlier_deliverable(history[after_message_count:])


def _project_artifact_rows(
    rows: list[Any], shown: list[Any] | None, *, display_only: bool, compact_artifacts: bool
) -> list[Any]:
    if not display_only:
        return rows
    if not compact_artifacts:
        return [artifact_scan_row(r) for r in rows]
    disp_index = _build_display_text_index(shown)
    return [
        slim
        for r in rows
        if (slim := compact_artifact_scan_row(r, display_text_index=disp_index)) != {"role": ""}
    ]


def compute_resume_compact_state(
    history: list[Any],
    shown: list[Any] | None,
    todo_state: Any,
    *,
    compact_artifacts: bool,
    display_only: bool,
) -> tuple[list[Any] | None, str, str]:
    """Compute ``(compact_messages_or_None, prefix_etag, transcript_etag)`` for caching on ``PreparedRows``."""
    cur_prefix = _prefix_etag(history, shown)
    cur_etag = wire_etag((cur_prefix, todo_state))
    compact_msgs = (
        _project_artifact_rows(history, shown, display_only=True, compact_artifacts=True)
        if (display_only and compact_artifacts)
        else None
    )
    return compact_msgs, cur_prefix, cur_etag


def apply_resume_compact_v2(
    *,
    history: list[Any],
    shown: list[Any] | None,
    todo_state: Any,
    display_only: bool,
    if_none_match: str | None,
    after_message_count: int | None,
    after_display_count: int | None,
    prefix_etag: str | None,
    compact_artifacts: bool = False,
    cached_slim: list[Any] | None = None,
    cached_compact: list[Any] | None = None,
    cached_prefix_etag: str | None = None,
    cached_transcript_etag: str | None = None,
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Return ``(transcript_fields, display_fields)`` applying conditional ``not_modified`` or
    append-only ``delta`` encoding when requested and verified against cryptographic prefix hashes."""
    want_etags = display_only or compact_artifacts or if_none_match is not None or prefix_etag is not None
    if want_etags:
        cur_prefix = cached_prefix_etag if cached_prefix_etag is not None else _prefix_etag(history, shown)
        cur_etag = cached_transcript_etag if cached_transcript_etag is not None else wire_etag((cur_prefix, todo_state))
    else:
        cur_prefix = None
        cur_etag = None

    if if_none_match and cur_etag and if_none_match == cur_etag:
        transcript = {
            "messages": [],
            "message_count": len(history),
            "todo_state": None,
            "transcript_etag": cur_etag,
            "prefix_etag": cur_prefix,
            "not_modified": True,
        }
        return transcript, ({"display_messages": []} if shown is not None else {})

    if _can_emit_delta(
        history=history,
        shown=shown,
        after_message_count=after_message_count,
        after_display_count=after_display_count,
        prefix_etag=prefix_etag,
    ):
        assert shown is not None and after_message_count is not None and after_display_count is not None
        tail_shown = shown[after_display_count:]
        tail_messages = _project_artifact_rows(
            history[after_message_count:], tail_shown, display_only=display_only, compact_artifacts=compact_artifacts
        )
        transcript = {
            "messages": tail_messages,
            "message_count": len(history),
            "todo_state": todo_state,
            "transcript_etag": cur_etag,
            "prefix_etag": cur_prefix,
            "delta": True,
            "base_message_count": after_message_count,
            "base_display_count": after_display_count,
        }
        return transcript, {"display_messages": tail_shown}

    if display_only and compact_artifacts and cached_compact is not None:
        messages = cached_compact
    elif display_only and not compact_artifacts and cached_slim is not None:
        messages = cached_slim
    else:
        messages = _project_artifact_rows(history, shown, display_only=display_only, compact_artifacts=compact_artifacts)
    transcript = {"messages": messages, "message_count": len(history), "todo_state": todo_state}
    if cur_etag is not None:
        transcript["transcript_etag"] = cur_etag
        transcript["prefix_etag"] = cur_prefix
    return transcript, ({"display_messages": shown} if shown is not None else {})


def _read_git_status_safe(path: str) -> Any:
    """Mirror ``/api/git/status`` path normalization and error-to-None fallback."""
    from hermes_cli import web_git
    from hermes_cli.web_server_files import _fs_path

    now = time.monotonic()
    held = _git_status.get(path)
    if held is not None and now - held[0] < _GIT_STATUS_TTL:
        return held[1]
    try:
        status = web_git.repo_status(str(_fs_path(path)))
        if len(_git_status) > 4 * _MAX_POLL_GIT_PATHS:
            _git_status.clear()
        _git_status[path] = (now, status)
        return status
    except Exception:  # health: allow BLE001 -- bad/non-repo path returns null like /api/git/status
        logger.debug("session.poll_activity git status failed for %r", path, exc_info=True)
        return None


async def _poll_one_session(connection: Any, sid: str) -> tuple[str, dict[str, Any]]:
    from gateway.session_activity import activity as read_activity
    from gateway.session_ancillary import read as read_ancillary

    sref = SessionRef(connection.actor.profile_id, sid)
    base_params = {"session_id": sid}
    entry: dict[str, Any] = {}
    sub_res, proc_res, act_res = await asyncio.gather(
        read_ancillary(connection, sref, base_params, kind="subagents"),
        read_ancillary(connection, sref, base_params, kind="processes"),
        read_activity(connection, sref, base_params),
        return_exceptions=True,
    )
    if isinstance(sub_res, dict):
        entry["subagents"] = sub_res.get("subagents", [])
    if isinstance(proc_res, dict):
        entry["processes"] = proc_res.get("processes", [])
    if isinstance(act_res, dict):
        entry["activity"] = act_res
    return sid, entry


def _validate_str_list(value: Any, field: str, limit: int) -> list[str]:
    if value is None:
        return []
    if not isinstance(value, list) or len(value) > limit:
        raise AuthorityRefusal("invalid_params", field=field)
    out: list[str] = []
    seen: set[str] = set()
    for item in value:
        if not isinstance(item, str) or not item:
            raise AuthorityRefusal("invalid_params", field=field)
        if item not in seen:
            seen.add(item)
            out.append(item)
    return out


def _parse_poll_activity_params(
    params: dict[str, Any],
) -> tuple[list[str], list[str], bool, str | None, str | None]:
    allowed = {"profile", "session_ids", "git_paths", "include_active_list", "current_session_id", "if_none_match"}
    if set(params) - allowed:
        raise AuthorityRefusal("invalid_params")
    session_ids = _validate_str_list(params.get("session_ids"), "session_ids", _MAX_POLL_SESSIONS)
    git_paths = _validate_str_list(params.get("git_paths"), "git_paths", _MAX_POLL_GIT_PATHS)
    include_active = params.get("include_active_list", True)
    if type(include_active) is not bool:
        raise AuthorityRefusal("invalid_params", field="include_active_list")
    current_sid = params.get("current_session_id")
    if current_sid is not None and not isinstance(current_sid, str):
        raise AuthorityRefusal("invalid_params", field="current_session_id")
    if_none_match = params.get("if_none_match")
    if if_none_match is not None and not isinstance(if_none_match, str):
        raise AuthorityRefusal("invalid_params", field="if_none_match")
    return session_ids, git_paths, include_active, current_sid, if_none_match


async def poll_activity(connection: Any, ref: Any, params: dict[str, Any]) -> dict[str, Any]:
    """Batched conditional idle-activity poll (``compact-wire-v2``): replaces per-tab
    ``subagent.list`` + ``process.list`` + ``session.activity`` + ``session.active_list`` +
    HTTP ``/api/git/status`` calls with one WS round trip and ETag short-circuit."""
    if "session:read" not in connection.actor.capabilities:
        raise AuthorityRefusal("permission_denied")
    session_ids, git_paths, include_active, current_sid, if_none_match = _parse_poll_activity_params(params)

    from gateway.session_active_list import active_list

    session_tasks = [_poll_one_session(connection, sid) for sid in session_ids]
    git_tasks = [asyncio.to_thread(_read_git_status_safe, p) for p in git_paths]
    coros: list[Any] = [*session_tasks, *git_tasks]
    if include_active:
        coros.append(
            active_list(connection, ref, {"current_session_id": current_sid} if current_sid else {})
        )
    results = await asyncio.gather(*coros)

    s_count, g_count = len(session_tasks), len(git_tasks)
    body: dict[str, Any] = {
        "sessions": {sid: data for sid, data in results[:s_count] if data},
        "git": dict(zip(git_paths, results[s_count : s_count + g_count])),
        "active_sessions": results[-1]["sessions"] if include_active else [],
    }
    etag = wire_etag(body)
    if if_none_match and if_none_match == etag:
        return {"etag": etag, "not_modified": True}
    return {**body, "etag": etag}
