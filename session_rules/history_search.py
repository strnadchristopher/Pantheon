"""Visibility rules for phrases matched against stored chat messages."""

import re
from typing import Any

from session_rules.turns import (
    MODEL_ONLY_DISPLAY_METADATA_KEY, TYPED_ASK, _display_metadata_str, _is_synthetic_compression_user_turn,
    extract_user_instruction_from_skill_message, project_compaction_message_for_display, sanitize_context,
)


_PRIVATE_BLOCK = re.compile(
    r"<\s*/?\s*(?:[\w.-]+:)?(?:think|thinking|reasoning|thought|reasoning_scratchpad|"
    r"思考|反思|推理|推敲|tool_?calls?|tool_result|function_calls?|function|arg_key|arg_value)\b",
    re.IGNORECASE,
)


def has_searchable_chat_phrase(message: dict[str, Any], needle: str) -> bool:
    """Confirm an index candidate in ordinary transcript text, including text parts of a message."""
    role = message.get("role")
    metadata = message.get("display_metadata") or {}
    if (role not in ("user", "assistant") or message.get("display_kind")
            or metadata.get(MODEL_ONLY_DISPLAY_METADATA_KEY)):
        return False
    displayed = project_compaction_message_for_display(message)
    if displayed is None or _is_synthetic_compression_user_turn(displayed):
        return False
    content = displayed.get("content")
    if role == "user" and (typed := _display_metadata_str(message, TYPED_ASK)) is not None:
        content = typed
    parts = content if isinstance(content, list) else [content]
    for part in parts:
        text = part.get("text") if isinstance(part, dict) and part.get("type") in (
            "text", "input_text", "output_text") else part
        if not isinstance(text, str):
            continue
        text = sanitize_context(text)
        if role == "user":
            text = extract_user_instruction_from_skill_message(text) or ""
        if needle in text.casefold() and not _PRIVATE_BLOCK.search(text):
            return True
    return False
