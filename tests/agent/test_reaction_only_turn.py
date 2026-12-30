"""A turn whose whole reply is a reaction is a complete turn.

The model reacts (react_to_message) and then has nothing to add. That empty final is the reply,
not a failure: one more provider call, no empty-response nudge or retry, no sentinel text, and the
turn closes with the reaction exit so the next prompt is not merged into this one.
"""

import json
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import pytest

from tools.react_to_message_tool import REACT_TO_MESSAGE_SCHEMA

_REACTED = json.dumps({"success": True, "row_id": 7, "reactions": [{"emoji": "👍", "author": "agent", "at": 1.0}]})


def _response(*, text="", calls=None):
    message = SimpleNamespace(content=text, tool_calls=calls, reasoning=None, reasoning_content=None,
                              reasoning_details=None)
    choice = SimpleNamespace(message=message, finish_reason="tool_calls" if calls else "stop")
    return SimpleNamespace(choices=[choice], model="test/model", usage=None)


def _react_call():
    return [SimpleNamespace(id="call_react", type="function",
                            function=SimpleNamespace(name="react_to_message", arguments='{"emoji": "👍"}'))]


@pytest.fixture
def agent(monkeypatch):
    from run_agent import AIAgent

    tool = {"type": "function", "function": REACT_TO_MESSAGE_SCHEMA}
    with (
        patch("tools.schemas.get_tool_definitions", return_value=[tool]),
        patch("tools.schemas.check_toolset_requirements", return_value={}),
        patch("agent.process_bootstrap.OpenAI"),
    ):
        agent = AIAgent(api_key="test-key-1234567890", base_url="https://openrouter.ai/api/v1",
                        model="test/model", quiet_mode=True, skip_context_files=True, skip_memory=True)
    agent.client = MagicMock()
    agent._cached_system_prompt = "You are helpful."
    agent._use_prompt_caching = False
    agent.tool_delay = 0
    agent.compression_enabled = False
    agent.save_trajectories = False
    monkeypatch.setattr("tools.calls.handle_function_call", MagicMock(return_value=_REACTED))
    monkeypatch.setattr("agent.retry_utils.jittered_backoff", lambda *_args, **_kwargs: 0)
    monkeypatch.setattr("agent.turn_empty_response.interruptible_backoff_sleep", lambda *_args, **_kwargs: None)
    monkeypatch.setattr(agent, "_persist_session", MagicMock())
    monkeypatch.setattr(agent, "_save_trajectory", MagicMock())
    monkeypatch.setattr(agent, "_cleanup_task_resources", MagicMock())
    return agent


def test_a_reaction_is_the_whole_reply(agent):
    replies = iter([_response(calls=_react_call()), _response()])
    agent.client.chat.completions.create.side_effect = lambda **_kwargs: next(replies)

    result = agent.run_conversation("Thanks, that fixed it!")

    assert agent.client.chat.completions.create.call_count == 2
    assert result["final_response"] == ""
    assert result["turn_exit_reason"] == "reaction_no_reply"
    assert not result.get("failed")
    wire = agent.client.chat.completions.create.call_args.kwargs["messages"]
    assert all("empty response" not in str(message.get("content") or "") for message in wire)
