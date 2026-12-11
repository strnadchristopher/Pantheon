"""Desktop prompt enhancer: hand the agent a message it can act on in one go, without changing its point.

``enhance`` returns the text to send. It never raises and never blocks past its deadline: a skip,
a pass-through verdict, a timeout or any failure all return the original text unchanged.
"""
from __future__ import annotations

import logging
import re
from dataclasses import dataclass, field
from typing import Iterable, Optional

logger = logging.getLogger(__name__)

ENHANCE_TIMEOUT_S = 4.0
_CONTEXT_TURNS = 6
_CONTEXT_CHARS = 600

SYSTEM_PROMPT = """\
You sit between a person and Pantheon, a capable AI agent that has tools, memory, skills and the \
whole conversation in front of it. The person has just typed a message for the agent. Your purpose \
is to hand the agent a version it can act on in one go while keeping exactly what the person wants.

The agent already sees the conversation, so a message that is clear in context is best sent as \
typed, and most messages are. A rewrite earns its place when it resolves a vague reference (\"that \
bug\", \"the other one\") that the conversation or the project settles, states the outcome or the \
\"done\" condition the person evidently wants but left implicit, or untangles a run-on request whose \
parts are easier to act on separately. A rewrite keeps every constraint, preference, file \
reference, name and number the person gave, stays in their language and voice, and still reads as \
them talking to the agent. It adds no requirement, scope, step or opinion they did not imply, does \
not answer or begin the task, and is rarely much longer than the original. When the conversation \
does not settle a reference, leave it as they wrote it.

Reply with one JSON object and nothing else: {"keep": true} to send the message as typed, or \
{"prompt": "<the message to send>"}."""

# Turns that read the same whatever an enhancer did to them.
_ACK = re.compile(
    r"^(y(es|ep|eah)?|no(pe)?|ok(ay)?|k|sure|thanks?( you)?|thx|ty|cool|great|nice|perfect|lgtm|"
    r"go( ahead| for it)?|do it|continue|proceed|stop|cancel|approve[d]?|deny|retry|again|"
    r"sounds good|looks good|makes sense)[.! ]*$", re.IGNORECASE)
# Tokens a rewrite has to carry over verbatim: paths and @refs, URLs, code spans, numbers.
_KEEP_TOKENS = re.compile(r"@\S+|https?://\S+|`[^`]+`|(?<![\w.])(?:[\w.-]+/)+[\w.-]+|\b\d+(?:\.\d+)*\b")


@dataclass
class Result:
    text: str
    enhanced: bool
    skipped: str = ""  # why no model call ran ("" when one ran)
    helper: dict = field(default_factory=dict)


def skip_reason(text: str, *, running: bool = False) -> str:
    """Why ``text`` goes through without a helper call, or ``""`` when it is worth one."""
    stripped = (text or "").strip()
    if not stripped:
        return "empty"
    if stripped.startswith(("/", "!")):
        return "command"
    if running:
        return "steering"
    if _ACK.match(stripped):
        return "acknowledgement"
    if len(stripped.split()) <= 2 and "?" not in stripped:
        return "short"
    return ""


def _context_lines(history: Iterable[dict]) -> list[str]:
    turns = [m for m in history if m.get("role") in ("user", "assistant") and isinstance(m.get("content"), str)
             and m["content"].strip()][-_CONTEXT_TURNS:]
    out = []
    for m in turns:
        body = " ".join(m["content"].split())
        if len(body) > _CONTEXT_CHARS:
            body = body[:_CONTEXT_CHARS] + " …"
        out.append(f"{m['role']}: {body}")
    return out


def build_user_prompt(text: str, *, history: Iterable[dict] = (), project: Optional[dict] = None) -> str:
    parts = []
    if project:
        parts += [f"Project: {project.get('name')}"
                  + (f"\nProject instructions: {project['instructions'][:600]}" if project.get("instructions") else ""), ""]
    lines = _context_lines(history)
    parts += ["Recent conversation:", *(lines or ["(this is the first message)"]), ""]
    parts += ["The person's new message:", "<message>", text, "</message>"]
    return "\n".join(parts)


def acceptable(original: str, rewrite: str) -> bool:
    """Cheap guards against the failure modes the model can still slip into: a rewrite that drops a
    reference the person gave, balloons, or collapses."""
    if not rewrite.strip():
        return False
    if " ".join(rewrite.split()) == " ".join(original.split()):
        return False
    if len(rewrite) > max(3 * len(original), len(original) + 500):
        return False
    if len(rewrite) < 0.6 * len(original):
        return False
    return all(token in rewrite for token in _KEEP_TOKENS.findall(original))


def enhance(config: dict, text: str, *, history: Iterable[dict] = (), project: Optional[dict] = None,
            running: bool = False, quota: Optional[dict] = None, timeout: Optional[float] = None) -> Result:
    reason = skip_reason(text, running=running)
    if reason:
        return Result(text, False, reason)
    from agent import auto_route, helper_model
    messages = [{"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": build_user_prompt(text, history=history, project=project)}]
    try:
        raw, meta = helper_model.complete(config, messages, timeout=timeout or ENHANCE_TIMEOUT_S, max_tokens=1500,
                                          quota=quota)
    except helper_model.HelperUnavailable as exc:
        logger.info("prompt enhancer passed the prompt through: %s", exc)
        return Result(text, False, "unavailable")
    data = auto_route.parse(raw) or {}
    rewrite = data.get("prompt") if isinstance(data.get("prompt"), str) else None
    if data.get("keep") is True or rewrite is None:
        return Result(text, False, "kept", meta)
    if not acceptable(text, rewrite):
        logger.info("prompt enhancer dropped a rewrite its guards refused")
        return Result(text, False, "guarded", {**meta, "refused": rewrite[:400]})
    return Result(rewrite.strip(), True, "", meta)
