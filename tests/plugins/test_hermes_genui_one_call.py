"""hermes-genui draws in one call: block_guide is optional, and a refusal carries the refused blocks' own fields.

The menu guide used to send every drawing through two tool rounds (block_guide, then show_blocks). The model now calls
show_blocks directly; when a block is refused for its fields, the refusal names how to write that type, so one retry
fixes it without asking block_guide.
"""

import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2] / "plugins" / "hermes-genui"


@pytest.fixture
def genui(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "home"))
    monkeypatch.delenv("HERMES_GENUI_GUIDE", raising=False)
    name = "hermes_genui_one_call_under_test"
    spec = importlib.util.spec_from_file_location(name, ROOT / "__init__.py", submodule_search_locations=[str(ROOT)])
    assert spec is not None and spec.loader is not None
    package = importlib.util.module_from_spec(spec)
    sys.modules[name] = package
    spec.loader.exec_module(package)
    from importlib import import_module

    modules = {part: import_module(f"{name}.{part}") for part in
               ("tools.show_blocks", "tools.block_guide", "core.catalog_text", "core.guide", "core.surface",
                "hooks.prompt_section", "hooks.visual_nudge")}
    modules["core.surface"].note_platform("one-call", "desktop")
    yield modules
    for key in [k for k in sys.modules if k == name or k.startswith(name + ".")]:
        del sys.modules[key]


def _draw(genui, blocks):
    return genui["tools.show_blocks"].show_blocks({"blocks": blocks}, session_id="one-call")


def test_a_refused_table_comes_back_with_the_table_spec(genui):
    answer = _draw(genui, [{"type": "heading", "text": "Phones"},
                           {"type": "table", "columns": ["Phone", "Price"], "rows": "not a list"}])

    assert answer.startswith("Not drawn.")
    assert genui["core.catalog_text"].spec("table") in answer
    assert "block_guide" not in answer  # the fix is in the answer itself


def test_each_refused_type_is_described_once_and_the_guides_stay_bounded(genui):
    tool = genui["tools.show_blocks"]
    bad_table = {"type": "table", "rows": "not a list"}
    bad_chart = {"type": "chart", "kind": "bar", "x": ["A"], "series": "nope"}
    answer = _draw(genui, [bad_table, bad_table, bad_chart])

    table, chart = genui["core.catalog_text"].spec("table"), genui["core.catalog_text"].spec("chart")
    assert answer.count(table) == 1 and answer.count(chart) == 1
    guides = answer.split("How to write them:\n", 1)[1]
    assert len(guides) <= tool.MAX_GUIDE_CHARS + tool.MAX_GUIDES


def test_guides_past_the_budget_are_left_out(genui, monkeypatch):
    tool = genui["tools.show_blocks"]
    monkeypatch.setattr(tool, "MAX_GUIDE_CHARS", len(genui["core.catalog_text"].spec("table")) + 10)

    assert tool._guides(["table", "chart"]) == [genui["core.catalog_text"].spec("table")]
    assert tool._guides(["sundial"]) == []


def test_a_valid_board_draws_in_one_call(genui):
    answer = _draw(genui, [{"type": "tiles", "items": [{"title": "Dispatch"}, {"title": "Atrium"}]},
                           {"type": "callout", "text": "Pick one to keep.", "tone": "tip"}])

    assert answer.startswith("Drawn.") and '::blocks{id="' in answer


def test_the_menu_guidance_makes_block_guide_optional(genui):
    assert genui["core.guide"].GUIDE == "menu"
    menu = genui["core.catalog_text"].menu()
    assert "call show_blocks once" in menu and "block_guide first only for a block you haven't used" in menu
    rule = genui["hooks.prompt_section"].draw_rule([], guide="menu")
    assert "call it directly" in rule and "block_guide first only" in rule
    assert len(genui["hooks.prompt_section"].DRAW) <= genui["hooks.prompt_section"].MAX_CHARS
    nudge = genui["hooks.visual_nudge"]
    assert nudge.visual_nudge("make me a budget dashboard", "local") == nudge.MENU_REMINDER
    assert "Call show_blocks once" in nudge.MENU_REMINDER and "only for a block" in nudge.MENU_REMINDER
    assert genui["tools.block_guide"].BLOCK_GUIDE_SCHEMA["description"].startswith("Optional")


@pytest.mark.parametrize("message", [
    "hows progress", "ok, execute the plan", "did the photo import finish?", "show me the logs", "status report please",
    "I reported this already, is it fixed?", "it's not a visual setting", "write that report for the other agent",
])
def test_work_and_status_messages_are_not_told_to_draw(genui, message):
    assert genui["hooks.visual_nudge"].visual_nudge(message, "desktop") is None


@pytest.mark.parametrize("message", [
    "make me a budget dashboard", "compare these two phones", "plan a weekend trip to Lisbon", "chart my spending",
    "show me a timeline of the launch", "give me an overview of the market", "find me pictures of Kyoto? show pictures of it",
])
def test_requests_for_something_drawn_still_are(genui, message):
    nudge = genui["hooks.visual_nudge"]
    assert nudge.visual_nudge(message, "desktop") == nudge.MENU_REMINDER
