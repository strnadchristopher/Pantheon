"""``message.start``'s ``user_message`` (``user-echo-v1``): the person's prompt that started the turn.

Every subscriber of a session gets ``message.start``; only the client that sent the prompt knew its
text. With this echo a second client (the phone, another window) paints the user bubble before the
reply streams. A client that sent the prompt itself recognises its own ``submission_id`` and keeps its
optimistic bubble instead. Machine turns (automation cards, hidden widget intents, wake-ups) carry no
echo: their ``display_kind`` path is unchanged.
"""

from __future__ import annotations

import mimetypes
import re
from collections.abc import Sequence
from pathlib import Path
from typing import Any

#: ``@session:<profile>/<id>`` / ``@session:<id>`` tokens (``apps/desktop-gpui/src/session_ref.rs``).
_SESSION_REF = re.compile(r"@session:[^\s]+")


def _session_refs(text: str) -> list[str]:
    refs = []
    for match in _SESSION_REF.finditer(text):
        token = match.group(0).rstrip(".,;:!?)\"'")
        if len(token) > len("@session:") and token not in refs:
            refs.append(token)
    return refs


def _attachment(path: str, mime: str | None) -> dict[str, str]:
    from agent.context_references import format_reference_value
    mime = mime or mimetypes.guess_type(path)[0] or "application/octet-stream"
    kind = "image" if mime.startswith("image/") else "file"
    # The token the transcript projects a stored user image row with (``session_history._user_image_display_text``).
    return {"name": Path(path).name, "mime": mime, "kind": kind, "path": path,
            "ref": f"@{kind}:{format_reference_value(path)}"}


def user_echo(text: Any, *, attachments: Sequence[tuple[str | None, str | None]] = (), submission_id: str | None = None,
              message_uid: str | None = None, agent_sender: dict[str, str] | None = None) -> dict[str, Any] | None:
    """The ``user_message`` object, or ``None`` when there is no person text to show."""
    if not isinstance(text, str):
        return None
    files = [_attachment(path, mime) for path, mime in attachments if isinstance(path, str) and path]
    if not text.strip() and not files:
        return None
    return {"text": text, "submission_id": submission_id or None, "message_uid": message_uid or None,
            "attachments": files, "session_refs": _session_refs(text),
            **({"agent_sender": agent_sender} if agent_sender else {})}


def admission_user_echo(row: dict) -> dict[str, Any] | None:
    """The echo of a claimed canonical admission row: a person's input only, the same boundary
    ``SessionAuthority._pending_receipt`` shows a viewer (no automation row, no hidden intent)."""
    payload = row.get("payload") or {}
    native = payload.get("native_text_v1") or {}
    if payload.get("local_automation_v1") or native.get("automation"):
        return None
    if (payload.get("display_v1") or {}).get("kind") == "hidden":
        return None
    text = payload.get("text")
    if text is None:
        text = (native.get("event") or {}).get("text", "")
    committed = payload.get("attachments_v1") or {}
    media = list(committed.get("media") or ())
    types = list(committed.get("media_types") or ())
    files = [(item.get("path"), types[index] if index < len(types) else None)
             for index, item in enumerate(media) if isinstance(item, dict)]
    return user_echo(text, attachments=files, submission_id=row.get("request_id"),
                     agent_sender=(payload.get("display_v1") or {}).get("sender"))
