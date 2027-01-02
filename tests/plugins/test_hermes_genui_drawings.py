"""hermes-genui's free-form blocks: a model's SVG becomes a themed scene, a mockup is checked, a draft is edited.

The apps paint the scene and never see the SVG, so what matters here is what gets through, what colour it gets, and
that mistakes a reader would see come back to the model in words it can act on.
"""

import importlib
import json
import sys
import types
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2] / "plugins" / "hermes-genui"
CATALOG = json.loads((ROOT / "core" / "catalog.json").read_text(encoding="utf-8-sig"))


@pytest.fixture(scope="module")
def genui():
    name = "hermes_genui_drawings_under_test"
    package = types.ModuleType(name)
    package.__path__ = [str(ROOT)]
    sys.modules[name] = package
    yield lambda part: importlib.import_module(f"{name}.{part}")
    for key in [k for k in sys.modules if k == name or k.startswith(name + ".")]:
        del sys.modules[key]


def _svg(inside, view="0 0 400 200"):
    return f'<svg viewBox="{view}">{inside}</svg>'


def _scene(genui, inside, **kwargs):
    scene, problems = genui("core.drawing").compile_svg(_svg(inside, **kwargs))
    assert problems == [] and scene is not None
    return scene["items"]


def test_the_catalog_examples_draw_and_read_as_text(genui):
    for entry in CATALOG["blocks"]:
        if entry["kind"] in ("drawing", "mockup", "draft"):
            assert genui("core.check").check_blocks([entry["example"]]) == []
            assert genui("hooks.text_fallback").blocks_as_text([entry["example"]]).strip()


@pytest.mark.parametrize("inside", [
    '<image href="file:///etc/passwd"/>', "<script>alert(1)</script>", "<foreignObject><b>x</b></foreignObject>",
    '<use href="#a"/>', '<rect width="9" height="9" transform="skewX(20)"/>', '<path d="M 1e400 0 L 5 5"/>',
    '<text transform="rotate(90)" x="5" y="5">Up</text>', "", "<rect", "<g>" * 40 + "</g>" * 40,
])
def test_what_cannot_be_drawn_is_refused_not_passed_on(genui, inside):
    scene, problems = genui("core.drawing").compile_svg(_svg(inside))
    assert scene is None and problems


def test_entities_and_doctypes_never_reach_the_parser(genui):
    bomb = '<!DOCTYPE svg [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;">]><svg viewBox="0 0 400 100"><text>&b;</text></svg>'
    assert genui("core.drawing").compile_svg(bomb)[0] is None


def test_every_colour_becomes_a_theme_colour(genui):
    drawing = genui("core.drawing")
    items = _scene(genui, '<rect width="50" height="50" fill="#1a1a1a"/><rect width="50" height="50" fill="#3b82f6"/>'
                          '<rect width="50" height="50" fill="url(#g)"/><path d="M0 0L9 9" stroke="#e11d48"/>'
                          '<text x="200" y="100" fill="white">Hi</text><g class="c-teal"><circle cx="99" cy="99" r="9"/>'
                          "</g>")
    assert all(item.get(part) in (None, *drawing.TONES) for item in items for part in ("fill", "stroke"))
    assert [i.get("fill") for i in items] == ["panel", "blue", "panel", None, "ink", "teal"]


def test_common_slips_still_draw(genui):
    items = _scene(genui, '<!-- a note --><defs><marker id="m"/></defs><text x="9" y="20">Food &amp; drink &rarr; R&D</text>')
    assert items[0]["t"] == "Food & drink → R&D"


def test_shapes_are_flattened_to_what_the_apps_paint(genui):
    items = _scene(genui, '<g transform="translate(10 20) scale(2)"><rect x="5" y="5" width="20" height="10" rx="3"/></g>'
                          '<path d="M0 0h10v5q5 5 10 0t10 0a5 5 0 0110 10z"/><path class="arr" d="M0 50H90"/>')
    assert {k: items[0][k] for k in "xywhr"} == {"x": 20, "y": 30, "w": 40, "h": 20, "r": 6}
    assert {s[0] for i in items if i["k"] == "path" for s in i["d"]} <= {"M", "L", "C", "Z"}
    line, head = items[-2:]
    assert line["d"] == [["M", 0, 50], ["L", 90, 50]] and head["d"][0] == ["M", 90, 50]
    assert head["fill"] == line["stroke"]


@pytest.mark.parametrize(("inside", "said"), [
    ('<text x="300" y="20">This runs far past the edge</text>', "past the edge"),
    ('<rect x="5" y="5" width="60" height="30"/><text x="10" y="25">Too wide for its box</text>', "its box is 60"),
    ('<text x="9" y="20">One two</text><text x="12" y="22">Three</text>', "on top of each other"),
])
def test_words_a_reader_could_not_read_go_back_to_the_model(genui, inside, said):
    block = {"type": "drawing", "alt": "x", "svg": _svg(inside)}
    problems = genui("core.check").check_blocks([block])
    assert len(problems) == 1 and said in problems[0]


def test_width_wraps_words(genui):
    items = _scene(genui, '<text x="10" y="20" width="90">A sentence that needs several lines</text>')
    assert len(items) > 1 and [i["y"] for i in items] == sorted({i["y"] for i in items})
    assert all(genui("core.drawing").text_width(i["t"], 14) <= 90 for i in items)


def test_the_apps_get_the_scene_and_never_the_svg(genui):
    good = {"type": "drawing", "alt": "x", "svg": _svg('<rect width="50" height="50"/>')}
    broken = {"type": "drawing", "alt": "In words", "svg": "<svg"}
    board = [{"type": "tabs", "tabs": [{"label": "A", "children": [good, broken]}]}]
    drawn, kept = genui("core.drawing").with_scenes(board)[0]["tabs"][0]["children"]
    assert drawn["scene"]["items"] and "svg" not in drawn
    assert kept == {"type": "drawing", "alt": "In words"}
    assert "svg" in board[0]["tabs"][0]["children"][0]  # the stored board is left as it was


@pytest.mark.parametrize(("node", "said"), [
    ({"blob": 1}, "node is one of"), ({"text": "a", "dot": "blue"}, "node is one of"), ("hi", "node is one of"),
    ({"text": "a", "tone": "#fff"}, "tone is one of"), ({"bar": 40}, "from 0 to 1"), ({"icon": "nope"}, "no icon"),
])
def test_a_mockup_says_what_is_wrong_and_where(genui, node, said):
    problems = genui("core.check").check_blocks([{"type": "mockup", "alt": "x", "body": [{"box": [node]}]}])
    assert len(problems) == 1 and problems[0].startswith("0.body.0.box.0: ") and said in problems[0]


def test_a_tag_inside_a_sentence_is_lifted_out_so_it_draws(genui):
    lift = genui("hooks.text_fallback")._own_paragraphs
    tag = '::blocks{id="7f3a09bc"}'
    assert lift(f"Here it is: {tag} Enjoy.") == f"Here it is:\n\n{tag}\n\nEnjoy."
    assert lift(f"- {tag}") == tag
    for untouched in (f"Paste `{tag}` yourself.", f"```\nsee {tag} here\n```", f"Hi\n\n{tag}\n\nBye"):
        assert lift(untouched) == untouched
