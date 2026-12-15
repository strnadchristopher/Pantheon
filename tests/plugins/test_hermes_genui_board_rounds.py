"""hermes-genui show_blocks: a new round of suggestions keeps the earlier board; an explicit edit updates in place.

Regression for a Home transcript where a second, different set of suggestions was written over the first
board's address, so the earlier reply's tag drew the new round after a refresh.
"""

import asyncio
import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2] / "plugins" / "hermes-genui"


@pytest.fixture
def genui(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "home"))
    name = "hermes_genui_rounds_under_test"
    spec = importlib.util.spec_from_file_location(name, ROOT / "__init__.py", submodule_search_locations=[str(ROOT)])
    assert spec is not None and spec.loader is not None
    package = importlib.util.module_from_spec(spec)
    sys.modules[name] = package
    spec.loader.exec_module(package)
    from importlib import import_module

    modules = {part: import_module(f"{name}.{part}") for part in
               ("tools.show_blocks", "core.store", "core.surface", "dashboard.plugin_api")}
    modules["core.surface"].note_platform("rounds", "desktop")
    yield modules
    for key in [k for k in sys.modules if k == name or k.startswith(name + ".")]:
        del sys.modules[key]


def _draw(genui, titles, **extra):
    blocks = [{"type": "tiles", "items": [{"title": t} for t in titles]}]
    answer = genui["tools.show_blocks"].show_blocks({"blocks": blocks, **extra}, session_id="rounds")
    return answer.rsplit('id="', 1)[1].split('"', 1)[0], answer


def _titles(genui, board_id, version=None):
    answer = asyncio.run(genui["dashboard.plugin_api"].get_block(board_id, version))
    return [item["title"] for item in answer["blocks"][0]["items"]], answer.get("version")


def test_a_new_round_of_suggestions_is_a_new_board_and_the_first_round_still_reads(genui):
    first, _ = _draw(genui, ["Dispatch", "Atrium", "Inbox"])
    second, _ = _draw(genui, ["The Threshold", "Black Atrium", "Kadath"])

    assert second != first
    # Refreshing or reopening either reply fetches its own address: each round keeps its own suggestions.
    assert _titles(genui, first) == (["Dispatch", "Atrium", "Inbox"], None)
    assert _titles(genui, second) == (["The Threshold", "Black Atrium", "Kadath"], None)


def test_an_explicit_edit_updates_the_same_live_board_and_keeps_its_history(genui):
    board, _ = _draw(genui, ["Dispatch", "Atrium", "Inbox"])
    same, answer = _draw(genui, ["Dispatch", "Atrium", "Inbox", "Archive"], target=board)

    assert same == board and "v2" in answer
    assert _titles(genui, board) == (["Dispatch", "Atrium", "Inbox", "Archive"], 2)
    assert _titles(genui, board, "1") == (["Dispatch", "Atrium", "Inbox"], 1)


def test_the_schema_reserves_target_for_edits_and_sends_new_rounds_to_a_new_board(genui):
    tool = genui["tools.show_blocks"]
    for guide in ("full", "menu"):
        schema = tool.schema(guide)
        target = schema["parameters"]["properties"]["target"]["description"]
        assert "another round of options" in target and "draw a new board" in target
        assert "a new round of options or suggestions is a new board" in schema["description"]
