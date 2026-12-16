import threading

import pytest

from hermes_cli import plugins_loader
from hermes_cli.plugins import PluginManager


def test_nested_plugin_load_runs_inline_on_deadline_worker(monkeypatch):
    monkeypatch.setattr(plugins_loader, "_resolve_plugin_load_timeout", lambda: 0.3)
    abandoned = []

    class Context:
        def __init__(self, name):
            self.name = name

        def _abandon_load(self):
            abandoned.append(self.name)

    observed_threads = []
    release = threading.Event()

    def outer_load():
        observed_threads.append(threading.current_thread())
        plugins_loader.run_with_load_deadline(
            "done", Context("done"), lambda: observed_threads.append(threading.current_thread()),
        )
        plugins_loader.run_with_load_deadline("hung", Context("hung"), release.wait)

    with pytest.raises(plugins_loader.PluginLoadTimeout):
        plugins_loader.run_with_load_deadline("outer", Context("outer"), outer_load)
    release.set()

    assert len(observed_threads) == 2
    assert observed_threads[0] is observed_threads[1]
    # The outer timeout abandons only contexts still loading, not a nested load that already finished.
    assert abandoned == ["outer", "hung"]


def test_missing_entry_warns_once_and_a_repaired_plugin_loads(tmp_path, monkeypatch, caplog):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    name = "entry-warn-once"
    directory = tmp_path / "plugins" / name
    directory.mkdir(parents=True)
    (directory / "plugin.yaml").write_text(f"name: {name}\nversion: 0.1.0\n")
    (tmp_path / "config.yaml").write_text(f"plugins:\n  enabled: [{name}]\n")
    manager = PluginManager()
    manager.discover_and_load()
    manager.discover_and_load(force=True)
    messages = [r for r in caplog.records if name in r.getMessage() and "No __init__.py" in r.getMessage()
                and r.levelname == "WARNING"]
    assert len(messages) == 1
    (directory / "__init__.py").write_text("def register(ctx):\n    pass\n")
    manager.discover_and_load(force=True)
    assert any(p["name"] == name and p["enabled"] for p in manager.list_plugins())
