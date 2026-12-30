"""Tests for hermes_cli.model_catalog — remote manifest fetch + cache + fallback."""

from __future__ import annotations

import json
import os
from pathlib import Path
from unittest.mock import patch

import pytest


@pytest.fixture
def isolated_home(tmp_path, monkeypatch):
    """Isolate HERMES_HOME + reset any module-level catalog cache per test."""
    home = tmp_path / ".hermes"
    home.mkdir()
    monkeypatch.setattr(Path, "home", lambda: tmp_path)
    monkeypatch.setenv("HERMES_HOME", str(home))

    # Force a fresh catalog module state for each test.
    import importlib
    from hermes_cli import model_catalog
    importlib.reload(model_catalog)
    yield home
    model_catalog.clear_fetch_backoff()


def _valid_manifest() -> dict:
    return {
        "version": 1,
        "updated_at": "2026-04-25T22:00:00Z",
        "metadata": {"source": "test"},
        "providers": {
            "openrouter": {
                "metadata": {"display_name": "OpenRouter"},
                "models": [
                    {"id": "anthropic/claude-opus-4.7", "description": "recommended"},
                    {"id": "openai/gpt-5.4", "description": ""},
                    {"id": "openrouter/elephant-alpha", "description": "free"},
                ],
            },
            "nous": {
                "metadata": {"display_name": "Nous Portal"},
                "models": [
                    {"id": "anthropic/claude-opus-4.7"},
                    {"id": "moonshotai/kimi-k2.6"},
                ],
            },
        },
    }


class TestValidation:
    def test_accepts_well_formed_manifest(self, isolated_home):
        from hermes_cli.model_catalog import _validate_manifest
        assert _validate_manifest(_valid_manifest()) is True

    def test_rejects_non_dict(self, isolated_home):
        from hermes_cli.model_catalog import _validate_manifest
        assert _validate_manifest("string") is False
        assert _validate_manifest([]) is False
        assert _validate_manifest(None) is False


    def test_rejects_non_string_model_id(self, isolated_home):
        from hermes_cli.model_catalog import _validate_manifest
        m = _valid_manifest()
        m["providers"]["openrouter"]["models"][0] = {"id": 42}
        assert _validate_manifest(m) is False


def test_default_uses_no_upstream_model_manifest(isolated_home, monkeypatch):
    from hermes_cli import model_catalog

    def unexpected(*args, **kwargs):
        pytest.fail("implicit manifest fetch")

    monkeypatch.setattr(model_catalog, "_fetch_manifest", unexpected)
    model_catalog._write_disk_cache(_valid_manifest())
    for url in ("", *model_catalog._RETIRED_CATALOG_URLS):
        monkeypatch.setattr("hermes_cli.config.load_config", lambda: {"model_catalog": {"url": url}})
        assert model_catalog.get_catalog(force_refresh=True) == {}
        assert model_catalog.get_default_model_from_cache("openrouter") is None


def test_operator_manifest_last_good_is_scoped_to_url_and_profile(isolated_home, monkeypatch, tmp_path):
    from hermes_cli import model_catalog

    url = "https://operator.example/models.json"
    cfg = {"model_catalog": {"url": url}}
    monkeypatch.setattr("hermes_cli.config.load_config", lambda: cfg)
    manifest = _valid_manifest()
    monkeypatch.setattr(model_catalog, "_fetch_manifest", lambda url, timeout: manifest)
    assert model_catalog.get_catalog(force_refresh=True) == manifest
    assert model_catalog._cache_path(url).is_file()

    def offline(*args, **kwargs):
        return None

    monkeypatch.setattr(model_catalog, "_fetch_manifest", offline)
    assert model_catalog.get_catalog(force_refresh=True) == manifest
    cfg["model_catalog"]["url"] = "https://other.example/models.json"
    assert model_catalog.get_catalog(force_refresh=True) == {}
    cfg["model_catalog"]["url"] = url
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "other-profile"))
    assert model_catalog.get_catalog(force_refresh=True) == {}


def test_stale_operator_override_returns_then_revalidates(isolated_home, monkeypatch):
    from hermes_cli import model_catalog

    url = "https://operator.example/openrouter.json"
    cfg = {"model_catalog": {"providers": {"openrouter": {"url": url}}}}
    monkeypatch.setattr("hermes_cli.config.load_config", lambda: cfg)
    monkeypatch.setattr(model_catalog, "_fetch_manifest", lambda url, timeout: _valid_manifest())
    previous = _valid_manifest()
    previous["providers"]["openrouter"]["models"] = [{"id": "vendor/previous"}]
    model_catalog._write_disk_cache(previous, url)
    cached = model_catalog._cache_path(url)
    os.utime(cached, (1, 1))

    with patch.object(model_catalog, "_spawn_catalog_swr_refresh") as warm:
        assert model_catalog.get_curated_openrouter_models() == [("vendor/previous", "")]
        warm.assert_called_once_with(url)
    assert model_catalog._catalog_for_url(url, 0, force_refresh=True) == _valid_manifest()
    assert model_catalog.get_curated_openrouter_models()[0][0] == "anthropic/claude-opus-4.7"


def test_invalid_operator_feed_does_not_replace_last_good(isolated_home, monkeypatch):
    from io import BytesIO
    from hermes_cli import model_catalog

    url = "https://operator.example/models.json"
    manifest = _valid_manifest()
    manifest["providers"]["openrouter"]["models"][0]["default"] = True
    monkeypatch.setattr("hermes_cli.config.load_config", lambda: {"model_catalog": {"url": url}})

    def source(request, *, timeout):
        assert request.full_url == url
        return BytesIO(json.dumps(manifest).encode())

    monkeypatch.setattr(model_catalog.urllib.request, "urlopen", source)
    assert model_catalog.get_catalog(force_refresh=True) == manifest
    assert model_catalog.get_default_model_from_cache("openrouter") == "anthropic/claude-opus-4.7"
    manifest["providers"]["openrouter"]["models"][0]["id"] = ["invalid-id"]
    assert model_catalog.get_catalog(force_refresh=True) != manifest
    assert model_catalog.get_default_model_from_cache("openrouter") == "anthropic/claude-opus-4.7"


def test_refresh_interval_honors_legacy_hours(isolated_home, monkeypatch):
    from hermes_cli import model_catalog

    monkeypatch.setattr("hermes_cli.config.load_config", lambda: {"model_catalog": {"ttl_minutes": 20}})
    assert model_catalog.refresh_interval_seconds() == 20 * 60
    monkeypatch.setattr("hermes_cli.config.load_config",
                        lambda: {"model_catalog": {"ttl_minutes": 20, "ttl_hours": 3}})
    assert model_catalog.refresh_interval_seconds() == 3 * 3600


class TestManifestMatchesInRepoLists:
    """Fail if the on-disk manifest is out of date relative to in-repo lists."""

    @staticmethod
    def _strip_volatile(catalog: dict) -> dict:
        """Drop fields that always change (timestamps) for diff comparison."""
        out = dict(catalog)
        out.pop("updated_at", None)
        return out

    def test_in_repo_lists_match_manifest(self):
        """``scripts/build_model_catalog.py`` output must match the committed file.

        If this fails, run ``python scripts/build_model_catalog.py`` and
        commit the regenerated ``website/static/api/model-catalog.json``.
        """
        # Resolve the repo root from this test file's location.
        repo_root = Path(__file__).resolve().parents[2]
        manifest_path = repo_root / "website" / "static" / "api" / "model-catalog.json"

        if not manifest_path.exists():
            pytest.skip(f"manifest missing at {manifest_path}")

        # Build expected catalog using the same script CI would.
        import importlib.util
        script_path = repo_root / "scripts" / "build_model_catalog.py"
        spec = importlib.util.spec_from_file_location("_build_model_catalog", script_path)
        mod = importlib.util.module_from_spec(spec)
        assert spec.loader is not None
        spec.loader.exec_module(mod)
        expected = mod.build_catalog()

        with open(manifest_path, encoding="utf-8") as fh:
            actual = json.load(fh)

        assert self._strip_volatile(actual) == self._strip_volatile(expected), (
            "website/static/api/model-catalog.json is out of sync with "
            "_PROVIDER_MODELS['nous'] / OPENROUTER_MODELS. "
            "Run: python scripts/build_model_catalog.py && "
            "git add website/static/api/model-catalog.json"
        )
