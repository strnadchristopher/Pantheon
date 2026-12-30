"""Tool calls of one outgoing request, projected onto the route that will read them.

A module of its own: a process left open across ``pantheon update`` keeps ``agent.reasoning_params`` in memory, and
files it imports later must not ask that for a name or keyword it does not have.
"""

from collections.abc import Callable
from typing import Any


def tool_call_projection(agent: Any, model: Callable[[], Any]) -> Callable[[dict], None]:
    """The in-place projection for the messages of ONE request: Codex Responses fields go (strict Chat
    Completions APIs answer 400/422 to them), and so does ``extra_content`` (Gemini thought_signature) unless the
    route reads it. New call dicts are built, so the stored history keeps every field for a later fallback.
    ``model`` answers the one that signs and reads the calls (MoA: the aggregator, not the preset name).

    Whether the route keeps signatures is the same for every message of a request, and asking re-checks the
    provider registry on disk, so it is asked once, at the first message with tool calls."""
    strip: frozenset[str] | None = None

    def project(message: dict) -> None:
        nonlocal strip
        calls = message.get("tool_calls")
        if not isinstance(calls, list) or not calls or not agent._should_sanitize_tool_calls():
            return
        if strip is None:
            strip = _stripped_fields(agent, model())
        message["tool_calls"] = [{k: v for k, v in call.items() if k not in strip} if isinstance(call, dict) else call
                                 for call in calls]
    return project


def _stripped_fields(agent: Any, model: Any) -> frozenset[str]:
    from agent.transports.chat_completions import RESPONSES_TOOL_CALL_FIELDS, _model_consumes_thought_signature

    keeps_signature = _model_consumes_thought_signature(model, agent.base_url, agent.provider)
    return frozenset(RESPONSES_TOOL_CALL_FIELDS if keeps_signature else RESPONSES_TOOL_CALL_FIELDS | {"extra_content"})
