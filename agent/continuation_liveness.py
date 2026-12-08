"""Recognize a final reply that hands work to an apparent background continuation."""

from __future__ import annotations

import re
import time

from agent.activity_ledger import ActivityEvent, ActivityKind, ActivityLedger
from agent.turn_liveness import activity_policy

NUDGE = ("[System liveness check] This reply promised ongoing work, but no notifying background "
         "process, subagent, scheduled job, heartbeat, or active goal is running. Do the next "
         "available step now, start a real continuation, or state what blocks you.")
CAP_NOTICE = "Liveness check: this reply promises ongoing work, but no continuation is running."

_CODE_OR_QUOTE = re.compile(r"```[\s\S]*?(?:```|\Z)|`[^`\n]*`|^\s*>.*$", re.MULTILINE)
_PROMISE = re.compile(
    r"\b(?:i|we)(?:['’]ll| will|(?: am| are|['’][mr]e?) going to)\s+(?:still\s+|now\s+)?"
    r"(?:keep\s+(?:at it|going|working|monitoring|checking|watching|you (?:posted|updated|informed))"
    r"|continue\b|stay on (?:it|this)|carry on\b|pick (?:it|this) back up"
    r"|(?:report|check|circle|come|get|follow|reach)\s+(?:back|in|up|out)\b"
    r"|(?:notify|update|ping|let) you\b|send (?:you )?(?:an?|the) (?:update|results?|report)\b)"
    r"|\b(?:i(?:['’]m| am)\s+|we(?:['’]re| are)\s+|(?:^|\n)\s*)"
    r"(?:working on (?:it|this|that)|on (?:it|the job)\b|(?:still )?(?:working|running|checking|monitoring|"
    r"processing|building|testing|investigating)\s+(?:on this|now|in the background)\b)"
    r"|\b(?:it|this|that|the [\w-]+) (?:is|are|['’]s) (?:still running|underway|running (?:now|in the background))\b",
    re.IGNORECASE,
)
_CONDITIONAL = re.compile(
    r"\b(?:if you|if you'd|if i had|when you (?:send|provide|approve|ask|confirm|return)|"
    r"once you (?:send|provide|approve|ask|confirm)|would you like|can't|cannot|won't)\b", re.IGNORECASE,
)


def promises_continuation(text: str) -> bool:
    """Inspect prose sentences for an unconditional first-person promise or claimed live work."""
    from agent.agent_runtime_helpers import trailing_continue_intent

    prose = _CODE_OR_QUOTE.sub("", text)
    for sentence in re.split(r"(?<=[.!?])\s+|\n+", prose):
        sentence = sentence.strip(" *#~-\t")
        if not _CONDITIONAL.search(sentence) and _PROMISE.search(sentence):
            return True
    return trailing_continue_intent(prose)


def check_false_continuation(agent, text: str) -> str | None:
    """Return the response guard's next action. One nudge per actual turn."""
    if not getattr(agent, "_stall_guards", True):  # preserve the existing stall-guard opt-out
        return None
    sid = getattr(agent, "session_id", None)
    if not isinstance(sid, str) or not sid:
        return None
    if not promises_continuation(text) or activity_policy().get("false_continuation") is False:
        return None

    from agent.session_liveness import live_background, session_lineage
    from gateway.session_context import get_session_env

    if live_background(session_lineage(sid, agent=agent), session_key=get_session_env("HERMES_SESSION_KEY", ""))[1]:
        return "has_background"
    turn = str(getattr(agent, "_current_turn_id", "") or "")
    capped = getattr(agent, "_liveness_nudged_turn", None) == turn
    agent._liveness_nudged_turn = turn
    ActivityLedger(sid).append(ActivityEvent(
        ActivityKind.FALSE_CONTINUATION, "Unbacked continuation", time.time(), turn,
        CAP_NOTICE if capped else f"{CAP_NOTICE} The agent was prompted to continue.",
    ))
    agent._emit_diagnostic_status(CAP_NOTICE if capped else f"{CAP_NOTICE} Prompting the agent to continue.")
    return "capped" if capped else "nudge"
