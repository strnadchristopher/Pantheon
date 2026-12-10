"""The GUI catalog must serve cached rows while a current custom endpoint is slow."""
from threading import Event, current_thread
from time import monotonic

from hermes_cli import model_switch_providers as providers
from hermes_cli import models


def test_current_custom_catalog_warms_off_the_nonblocking_picker_thread(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr("agent.models_dev.fetch_models_dev", lambda *a, **kw: {})
    monkeypatch.setattr(models, "cached_provider_model_ids", lambda *a, **kw: [])
    started, release, finished = Event(), Event(), Event()
    caller = current_thread()
    probe_threads = []

    def slow_catalog(*args, **kwargs):
        probe_threads.append(current_thread())
        started.set()
        release.wait(10)
        finished.set()
        return ["fresh-model"]

    monkeypatch.setattr(providers, "_fetch_picker_live_models", slow_catalog)
    try:
        before = monotonic()
        rows = providers.list_authenticated_providers(
            current_provider="custom", current_base_url="http://127.0.0.1:9/v1",
            current_model="configured-model", user_providers={}, custom_providers=[],
            probe_custom_providers=False, probe_current_custom_provider=True,
            for_picker=True, non_blocking_catalogs=True,
        )
        elapsed = monotonic() - before
        assert any("configured-model" in row["models"] for row in rows)
        assert started.wait(2), "the catalog should continue warming"
        assert caller not in probe_threads, "live probe blocked the picker request"
        print(f"Custom provider cached request: {elapsed * 1000:.2f}ms (probe held until request returns)")
    finally:
        release.set()
        if started.is_set():
            assert finished.wait(2)
