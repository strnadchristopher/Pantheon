"""Building a request settles each question about its stored tool rows once, not once per message."""
import json

import pytest

from agent import replay_cleanup
from agent.chat_completion_helpers import _iteration_summary_api_messages
from agent.turn_context import build_api_messages
from tests.agent.test_image_replay import _Agent

DONE = {"role": "assistant", "content": "done"}


def _batch(**over):
    call = {"id": "a", "call_id": "a", "response_item_id": "fc_a", "type": "function",
            "function": {"name": "terminal", "arguments": "{}"}, **over}
    return [{"role": "user", "content": "go"}, {"role": "assistant", "content": "", "tool_calls": [call]},
            {"role": "tool", "tool_call_id": "a", "tool_name": "terminal", "content": json.dumps({"output": "ok"})}, DONE]


class _Route(_Agent):
    base_url = "https://example.invalid/v1"
    prefill_messages = _cached_system_prompt = None
    _image_rejecting_models = frozenset()

    @staticmethod
    def _sanitize_api_messages(messages):
        return messages

    @staticmethod
    def _drop_thinking_only_and_merge_users(messages):
        return messages

    @staticmethod
    def _should_sanitize_tool_calls():
        return True


def _main_request(agent, rows):
    return build_api_messages(agent, rows, current_turn_user_idx=len(rows) - 1, ext_prefetch_cache="",
                              plugin_user_context="", moa_config=None, active_system_prompt="sys")[0]


def test_a_request_parses_each_stored_result_once(monkeypatch):
    read, original = [], replay_cleanup.is_interrupted_tool_result
    monkeypatch.setattr(replay_cleanup, "is_interrupted_tool_result", lambda text: read.append(text) or original(text))
    rows = _batch() * 5
    assert replay_cleanup.canonicalize_replay_history(rows, now=0.0) == rows
    assert len(read) == 5


@pytest.mark.parametrize("build", [_main_request, _iteration_summary_api_messages])
@pytest.mark.parametrize("keeps", [True, False])
def test_a_request_asks_its_route_once_and_treats_every_call_alike(monkeypatch, build, keeps):
    asked = []
    monkeypatch.setattr("agent.transports.chat_completions._model_consumes_thought_signature",
                        lambda *a, **k: asked.append(a) or keeps)
    rows = [*_batch(extra_content={"google": {"thought_signature": "s"}}) * 30, {"role": "user", "content": "next"}]
    calls = [call for row in build(_Route(), rows) for call in row.get("tool_calls") or ()]
    assert len(calls) == 30 and len(asked) == 1
    assert {"extra_content" in call for call in calls} == {keeps}
    assert not any("response_item_id" in call for call in calls)
    assert all("response_item_id" in row["tool_calls"][0] for row in rows if row.get("tool_calls"))  # history untouched
