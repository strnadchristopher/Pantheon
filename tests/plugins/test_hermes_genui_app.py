"""hermes-genui app block: model-authored state, controls, results, buttons and notes, checked before storing and
read as text where boards can't draw.

The grammar stays bounded: every formula, button change and {hole} may only name the app's own state and the plain
helpers; unknown control kinds and out-of-range counts are refused with a message the model can act on.
"""

import copy
import importlib.util
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2] / "plugins" / "hermes-genui"
CATALOG = json.loads((ROOT / "core" / "catalog.json").read_text(encoding="utf-8-sig"))
EXAMPLE = next(e["example"] for e in CATALOG["blocks"] if e["kind"] == "app")


@pytest.fixture
def genui(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "home"))
    name = "hermes_genui_app_under_test"
    spec = importlib.util.spec_from_file_location(name, ROOT / "__init__.py", submodule_search_locations=[str(ROOT)])
    assert spec is not None and spec.loader is not None
    package = importlib.util.module_from_spec(spec)
    sys.modules[name] = package
    spec.loader.exec_module(package)
    from importlib import import_module

    modules = {part: import_module(f"{name}.{part}") for part in
               ("core.check", "core.surface", "tools.show_blocks", "hooks.text_fallback", "blocks.formula",
                "blocks.app", "core.catalog_text")}
    modules["core.surface"].note_platform("app", "desktop")
    yield modules
    for key in [k for k in sys.modules if k == name or k.startswith(name + ".")]:
        del sys.modules[key]


def _problems(genui, block):
    return genui["core.check"].check_blocks([block])


def _with(**changes):
    block = copy.deepcopy(EXAMPLE)
    block.update(changes)
    return block


def test_the_catalog_example_is_a_valid_app_and_draws(genui):
    assert _problems(genui, EXAMPLE) == []
    answer = genui["tools.show_blocks"].show_blocks({"blocks": [EXAMPLE]}, session_id="app")
    assert answer.startswith("Drawn.")


@pytest.mark.parametrize(("change", "expected"), [
    ({"state": {"2x": 1}}, 'state maps names like "total"'),
    ({"state": {f"k{i}": i for i in range(9)}}, "at most 8 names"),
    ({"controls": [{"kind": "dial", "bind": "tip", "label": "Tip"}]}, 'unknown control kind "dial": use number'),
    ({"controls": [{"kind": "stepper", "bind": "max", "label": "M"}]}, "not a helper's name"),
    ({"controls": [{"kind": "slider", "bind": "tip", "label": "Tip", "min": 5}]}, "a slider needs min and max"),
    ({"controls": [{"kind": "choice", "bind": "tip", "label": "Tip", "options": [1]}]}, "a choice needs 2-6"),
    ({"controls": [{"kind": "toggle", "bind": "a"}] * 7}, "controls is a list of at most 6"),
    ({"show": [{"label": "Each", "formula": "total/guests"}]}, 'formula uses "guests", which is not a state key'),
    ({"show": [{"label": "Each", "formula": "fetch(total)"}]}, 'formula calls "fetch"'),
    ({"actions": [{"label": "Go", "set": {"score": "score+1"}}]}, 'set changes "score"'),
    ({"actions": [{"label": "Ask", "send": "/reset"}]}, "can't start with"),
    ({"actions": [{"label": "Ask"}]}, "set ({name: formula}) or send"),
    ({"when": [{"if": "people >", "text": "Hi"}]}, "if: formula"),
    ({"when": [{"if": "people>1", "text": "Hi", "tone": "loud"}]}, "tone is good, warn, bad or info"),
    ({"text": "Each pays {total/guests}"}, "{total/guests}"),
    ({"controls": [], "actions": []}, "at least one control or action"),
])
def test_an_app_is_refused_with_a_message_the_model_can_act_on(genui, change, expected):
    problems = _problems(genui, _with(**change))
    assert problems and any(expected in p for p in problems), problems


def test_a_refused_app_carries_the_app_spec(genui):
    answer = genui["tools.show_blocks"].show_blocks(
        {"blocks": [_with(controls=[{"kind": "dial", "bind": "tip"}])]}, session_id="app")
    assert genui["core.catalog_text"].spec("app") in answer


def test_new_binds_count_as_names_and_buttons_can_send_with_holes(genui):
    counter = {"type": "app", "title": "Counter",
               "controls": [{"kind": "stepper", "bind": "count", "label": "Count", "min": 0}],
               "show": [{"label": "Count", "formula": "count", "big": True}],
               "actions": [{"label": "+1", "set": {"count": "count+1"}},
                           {"label": "Share", "send": "I counted to {count}"}]}
    assert _problems(genui, counter) == []


@pytest.mark.parametrize(("formula", "names", "value"), [
    ("total*(1+tip/100)/people", {"total": 86.4, "tip": 18, "people": 3}, pytest.approx(33.984)),
    ("if(people>8, 1, 0)", {"people": 9}, 1.0),
    ("-2^2", {}, -4.0),
    ("2^3^2", {}, 512.0),
    ("round(2.5) + round(1.005, 1)", {}, 4.0),
    ("clamp(x, 0, 10) + mod(-1, 3) + floor(2.7) + ceil(2.1)", {"x": 12}, 17.0),
    ("emi(p, r, n)", {"p": 1, "r": 1, "n": 1}, None),
    ("1/0", {}, None),
    ("x y", {"x": 1, "y": 1}, None),
])
def test_the_text_side_reads_formulas_as_desktop_does(genui, formula, names, value):
    assert genui["blocks.formula"].evaluate(formula, names) == value


def test_the_text_fallback_shows_the_starting_state_worked_out(genui):
    text = genui["hooks.text_fallback"].blocks_as_text([EXAMPLE])
    assert text.splitlines()[:3] == [
        "**Split the bill**",
        "Bill $86.40 · People 3 · Tip 18% · Round up off",
        "- **Each pays: $33.98**",
    ]
    assert "- Tip: $15.55" in text and "3 people, 18% tip." in text
    assert "service charge" not in text  # the note's condition (people > 8) doesn't hold at the start
    assert text.endswith("_Live in Hermes Desktop: Reset._")


def test_a_formula_the_text_side_cannot_work_out_is_shown_as_written(genui):
    block = {"type": "app", "state": {"p": 100000},
             "controls": [{"kind": "slider", "bind": "r", "label": "Rate", "min": 1, "max": 12}],
             "show": [{"label": "EMI", "formula": "emi(p, r, 20)", "unit": "₹"}]}
    assert "- EMI: worked out in Hermes Desktop (emi(p, r, 20))" in genui["blocks.app"].text_app(block)
