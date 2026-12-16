"""Desktop next-prompt suggestion: one short guess at what the person will type next.

The composer shows it as dim placeholder text; Tab or Right takes it, typing replaces it. Only the
last exchange is read (the person's last message and the tail of the reply, both clipped), never
the full conversation, so a suggestion costs one small helper-model call per settled turn.
``suggest`` never raises: a skip, a refusal, a timeout or any failure returns ``None``.
"""
from __future__ import annotations

import logging
import re
from typing import Optional

logger = logging.getLogger(__name__)

SUGGEST_TIMEOUT_S = 3.0
MAX_TOKENS = 40
MAX_CHARS = 120
_USER_CHARS = 400
_REPLY_CHARS = 1200

SYSTEM_PROMPT = """\
You predict the next message a person will send to their AI agent. You see only their last message \
and the end of the agent's reply. Write the single most likely short next message, in the person's \
own voice and language, as they would type it: a follow-up request, a confirmation with a next step, \
or a question about the reply. Keep it under 15 words, with no quotes, no preamble and no explanation. \
If no next message is reasonably predictable, reply with exactly NONE."""

_PREFIX = re.compile(r"^(?:next message|user|me|you)\s*:\s*", re.IGNORECASE)


def _clip_head(text: str, limit: int) -> str:
    body = " ".join((text or "").split())
    return body if len(body) <= limit else body[:limit] + " …"


def _clip_tail(text: str, limit: int) -> str:
    body = " ".join((text or "").split())
    return body if len(body) <= limit else "… " + body[-limit:]


def build_user_prompt(last_user: str, reply: str) -> str:
    return "\n".join([
        "Their last message:", "<message>", _clip_head(last_user, _USER_CHARS), "</message>", "",
        "End of the agent's reply:", "<reply>", _clip_tail(reply, _REPLY_CHARS), "</reply>"])


def clean(raw: str, last_user: str = "") -> Optional[str]:
    """One line the composer can show, or ``None`` when the answer is unusable."""
    line = next((part.strip() for part in (raw or "").splitlines() if part.strip()), "")
    line = _PREFIX.sub("", line).strip().strip('"“”\'`').strip()
    if not line or line.upper().rstrip(".") == "NONE":
        return None
    if line.startswith(("/", "!")):
        return None  # never suggest a command: taking it should not run anything unexpected
    if len(line) > MAX_CHARS:
        return None
    if " ".join(line.lower().split()) == " ".join((last_user or "").lower().split()):
        return None
    return line


def suggest(config: dict, last_user: str, reply: str, *, quota: Optional[dict] = None,
            timeout: Optional[float] = None) -> Optional[str]:
    if not (last_user or "").strip() or not (reply or "").strip():
        return None
    from agent import helper_model
    messages = [{"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": build_user_prompt(last_user, reply)}]
    try:
        raw, _meta = helper_model.complete(config, messages, timeout=timeout or SUGGEST_TIMEOUT_S,
                                           max_tokens=MAX_TOKENS, quota=quota)
    except helper_model.HelperUnavailable as exc:
        logger.info("next-prompt suggestion unavailable: %s", exc)
        return None
    except Exception:  # health: allow BLE001 -- a suggestion is never worth an error
        logger.debug("next-prompt suggestion failed", exc_info=True)
        return None
    return clean(raw, last_user)
