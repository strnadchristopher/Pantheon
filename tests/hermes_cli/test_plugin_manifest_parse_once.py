"""The plugin list asks every manifest for its UI and settings on each poll: unchanged files parse once."""
import hermes_yaml

from hermes_cli.native_plugin_protocol import descriptor
from hermes_cli.plugins_settings.fields import plugin_settings_fields

_MANIFEST = """name: demo
label: {label}
native_ui:
  version: 1
  entry: ui.py
  contributions: [{{id: a, title: A, area: Page}}]
config_schema:
  tags: {{type: list, default: [x]}}
"""


def test_unchanged_manifest_parses_once_edits_are_seen_and_results_are_private(tmp_path, monkeypatch):
    (tmp_path / "ui.py").write_text("")
    manifest = tmp_path / "plugin.yaml"
    manifest.write_text(_MANIFEST.format(label="One"), encoding="utf-8-sig")
    parses = []
    safe_load = hermes_yaml.safe_load

    def counted(stream):
        text = stream if isinstance(stream, str) else getattr(stream, "name", "")
        if "native_ui" in text or text == str(manifest):  # not the config.yaml read beside it
            parses.append(1)
        return safe_load(stream)
    monkeypatch.setattr(hermes_yaml, "safe_load", counted)

    first, fields = descriptor(tmp_path, "demo"), plugin_settings_fields("demo", tmp_path)
    assert (first["name"], fields[0]["value"]) == ("One", ["x"])
    first["contributions"].clear()
    fields[0]["value"].append("mutated by a caller")
    assert len(descriptor(tmp_path, "demo")["contributions"]) == 1
    assert plugin_settings_fields("demo", tmp_path)[0]["value"] == ["x"]
    assert len(parses) == 1

    manifest.write_text(_MANIFEST.format(label="Two"), encoding="utf-8")
    assert descriptor(tmp_path, "demo")["name"] == "Two"
    assert len(parses) == 2
