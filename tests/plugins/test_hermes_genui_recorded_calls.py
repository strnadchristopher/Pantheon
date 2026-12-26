"""hermes-genui recorded calls: a kept page replays only reads, judged by the tool's verb when no hint says otherwise."""

import importlib.util
from pathlib import Path

import pytest

CALLS = Path(__file__).resolve().parents[2] / "plugins" / "hermes-genui" / "core" / "pages" / "calls.py"


@pytest.fixture(scope="module")
def recorded():
    spec = importlib.util.spec_from_file_location("hermes_genui_recorded_calls_under_test", CALLS)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _problems(recorded, tool, **kwargs):
    return recorded.check_calls([{"id": "one", "tool": f"mcp__srv__{tool}"}], ["srv"], **kwargs)


@pytest.mark.parametrize("tool", [
    "delete_list", "delete_search", "mark_read", "update_query", "create_view", "deleteList", "gmail_mark_read",
    "gmail_create_label", "close_incident"])
def test_a_write_verb_is_refused_whatever_it_acts_on(recorded, tool):
    assert _problems(recorded, tool) == [f"calls.0: mcp__srv__{tool} changes things; a page only reads"]


@pytest.mark.parametrize("tool", ["get_draft", "gmail_get_draft", "list_labels", "cindral_list_findings", "read_post"])
def test_a_read_verb_is_accepted_whatever_it_acts_on(recorded, tool):
    assert _problems(recorded, tool) == []


def test_a_known_read_only_tool_is_accepted_by_its_hint(recorded):
    assert _problems(recorded, "mark_read", read_only=lambda tool: True) == []
