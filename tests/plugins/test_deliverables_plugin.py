"""hermes-deliverables: the `deliverable` tool's checks, its ack, its prompt rule and its bundled discovery.

The tool is stateless, so every behaviour is a pure function of one call; discovery runs the real PluginManager
against an isolated HERMES_HOME.
"""

import json
from importlib import import_module

import pytest

deliverable = import_module("plugins.hermes-deliverables.deliverable")
plugin = import_module("plugins.hermes-deliverables")


@pytest.fixture(autouse=True)
def _isolate_env(tmp_path, monkeypatch):
    home = tmp_path / ".hermes"
    home.mkdir()
    monkeypatch.setenv("HERMES_HOME", str(home))
    return home


def call(**params):
    return json.loads(deliverable.deliverable(params))


# ── ack ──────────────────────────────────────────────────────────────────────


def test_metric_call_acks_with_its_id_and_kind():
    assert call(id="tests", domain="Pantheon tests", label="Tests", value=1240, better="lower") == {
        "ok": True, "id": "tests", "kind": "metric"}


def test_stats_call_acks_as_stats():
    stats = [{"name": "avg FPS", "value": 58.4, "better": "higher"}, {"name": "hitches", "value": 3, "better": "lower"}]
    assert call(id="fps", domain="Archie · GTA VI", stats=stats) == {"ok": True, "id": "fps", "kind": "stats"}


def test_image_call_acks_for_an_existing_absolute_path_and_for_a_url(tmp_path):
    shot = tmp_path / "page.png"
    shot.write_bytes(b"\x89PNG\r\n\x1a\n")
    assert call(id="page", domain="Gimme", image=str(shot), caption="Hero")["kind"] == "image"
    assert call(id="page", domain="Gimme", image=f"file://{shot}")["kind"] == "image"
    assert call(id="page", domain="Gimme", image="https://example.com/a.png")["kind"] == "image"


def test_status_only_update_is_accepted_without_a_kind():
    assert call(id="tests", domain="Pantheon tests", status="done") == {"ok": True, "id": "tests"}


def test_ack_stays_tiny_and_never_echoes_the_payload(tmp_path):
    out = deliverable.deliverable({"id": "loc", "domain": "Repo", "label": "Lines of code", "value": 48210,
                                   "unit": "lines", "target": 40000, "baseline": 52000})
    assert len(out) < 80 and "48210" not in out


# ── forgiving parse ──────────────────────────────────────────────────────────


def test_numeric_strings_and_direction_alias_are_understood():
    update = deliverable.parse({"id": 7, "domain": " Pantheon   tests ", "value": "1,240", "direction": "down"})
    assert update == {"id": "7", "domain": "Pantheon tests", "value": 1240, "better": "lower"}


def test_json_string_arguments_parse_like_an_object():
    assert deliverable.parse('{"id": "a", "domain": "b", "value": 2.5}')["value"] == 2.5


def test_integral_floats_become_ints_so_the_panel_does_not_show_1240_0():
    assert deliverable.parse({"id": "a", "domain": "b", "value": 1240.0})["value"] == 1240


# ── refusals: the model hears what to fix and nothing raises ─────────────────


@pytest.mark.parametrize(("params", "reason"), [
    ({"domain": "d", "value": 1}, "id is required"),
    ({"id": "a", "value": 1}, "domain is required"),
    ({"id": "a", "domain": "d"}, "nothing to show"),
    ({"id": "a", "domain": "d", "value": True}, "value must be a number"),
    ({"id": "a", "domain": "d", "value": "12 tests"}, "value must be a number"),
    ({"id": "a", "domain": "d", "value": float("nan")}, "finite"),
    ({"id": "a", "domain": "d", "value": float("inf")}, "finite"),
    ({"id": "a", "domain": "d", "value": 1, "better": "sideways"}, '"lower" or "higher"'),
    ({"id": "a", "domain": "d", "status": "paused"}, '"active" or "done"'),
    ({"id": "a", "domain": "d", "stats": []}, "non-empty list"),
    ({"id": "a", "domain": "d", "stats": [{"name": "x", "value": 1}, {"name": "x", "value": 2}]}, "repeats"),
    ({"id": "a", "domain": "d", "stats": [{"name": "x"}]}, "stats[0].value must be a number"),
    ({"id": "a", "domain": "d", "stats": [{"name": str(i), "value": i} for i in range(9)]}, "at most 8"),
    ({"id": "a", "domain": "d", "value": 1, "image": "https://x/a.png"}, "one of value, stats or image"),
    ({"id": "a", "domain": "d", "image": "shots/page.png"}, "absolute path"),
    ({"id": "a", "domain": "d", "image": "data:image/png;base64,AAAA"}, "not inline data"),
    ({"id": "a", "domain": "d", "image": "/definitely/not/here.png"}, "not found"),
    ({"id": "a", "domain": "d" * 49, "value": 1}, "at most 48"),
    ({"id": ["a"], "domain": "d", "value": 1}, "id must be text"),
])
def test_bad_calls_are_refused_with_a_reason(params, reason):
    out = call(**params)
    assert out["ok"] is False
    assert reason in out["error"]


@pytest.mark.parametrize("raw", [None, 5, ["id"], "not json", '"a string"'])
def test_handler_never_raises_on_garbage(raw):
    out = json.loads(deliverable.deliverable(raw))
    assert out == {"ok": False, "error": "arguments must be a JSON object"}


# ── schema and prompt surface ────────────────────────────────────────────────


def test_schema_requires_only_id_and_domain_and_matches_the_tool_name():
    assert deliverable.SCHEMA["name"] == "deliverable"
    assert deliverable.SCHEMA["parameters"]["required"] == ["id", "domain"]


def test_catalog_line_is_the_whole_first_sentence():
    """Deferred tools are listed by their first sentence (clipped at 80 chars): it must say when to use the tool."""
    from tools.tool_search_catalog import _short_desc

    line = _short_desc(deliverable.DESCRIPTION)
    assert not line.endswith("…") and "outcome" in line


def test_desktop_is_told_when_to_publish_and_other_surfaces_not_to_call():
    assert deliverable.prompt_rule({"platform": "desktop"}) == deliverable.DESKTOP_RULE
    assert deliverable.prompt_rule({"platform": "local"}) == deliverable.DESKTOP_RULE
    assert len(deliverable.DESKTOP_RULE) <= plugin.PROMPT_MAX_CHARS
    assert deliverable.prompt_rule({"platform": "telegram"}) == deliverable.TEXT_RULE
    assert deliverable.prompt_rule({}) == deliverable.TEXT_RULE
    assert len(deliverable.TEXT_RULE) <= plugin.PROMPT_MAX_CHARS


def test_register_adds_the_tool_and_the_prompt_section():
    seen = {}

    class Ctx:
        def register_tool(self, **kwargs):
            seen["tool"] = kwargs

        def register_system_prompt_section(self, section_id, content, *, max_chars):
            seen["section"] = (section_id, content, max_chars)

    plugin.register(Ctx())
    assert seen["tool"]["name"] == "deliverable" and seen["tool"]["toolset"] == "hermes_deliverables"
    assert seen["section"][0] == "hermes-deliverables"


def test_manifest_lists_the_registered_tool():
    import hermes_yaml as yaml
    from pathlib import Path

    manifest = yaml.safe_load((Path(plugin.__file__).parent / "plugin.yaml").read_text(encoding="utf-8"))
    assert manifest["name"] == "hermes-deliverables"
    assert manifest["provides_tools"] == ["deliverable"]


# ── bundled discovery: opt-in, so the stock prompt surface is unchanged ──────


def test_bundled_plugin_is_discovered_but_not_loaded_by_default():
    from hermes_cli import plugins as pmod

    mgr = pmod.PluginManager()
    mgr.discover_and_load()
    loaded = mgr._plugins["hermes-deliverables"]
    assert loaded.manifest.source == "bundled"
    assert not loaded.enabled and not loaded.tools_registered


def test_enabled_plugin_registers_the_tool_and_renders_only_off_desktop(_isolate_env):
    import hermes_yaml as yaml
    from hermes_cli import plugins as pmod
    from tools.registry import registry

    (_isolate_env / "config.yaml").write_text(yaml.safe_dump({"plugins": {"enabled": ["hermes-deliverables"]}}))
    mgr = pmod.PluginManager()
    mgr.discover_and_load()
    try:
        loaded = mgr._plugins["hermes-deliverables"]
        assert loaded.enabled, loaded.error
        assert loaded.tools_registered == ["deliverable"]
        entry = registry.get_entry("deliverable", scope=mgr.scope_key)
        assert json.loads(entry.handler({"id": "t", "domain": "d", "value": 3})) == {
            "ok": True, "id": "t", "kind": "metric"}
        desktop = [s.content for s in mgr.render_system_prompt_sections({"platform": "desktop"})]
        telegram = [s.content for s in mgr.render_system_prompt_sections({"platform": "telegram"})]
        assert any(deliverable.DESKTOP_RULE in text for text in desktop)
        assert not any(deliverable.TEXT_RULE in text for text in desktop)
        assert any(deliverable.TEXT_RULE in text for text in telegram)
    finally:
        mgr.unload("hermes-deliverables")
