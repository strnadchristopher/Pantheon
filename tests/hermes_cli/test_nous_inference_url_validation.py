"""Regression tests for Nous inference endpoint validation.

The host allowlist covers network-sourced URLs. Explicit public API keys
are restricted to the public endpoint, even with old Portal state or a
configured endpoint override.
"""

from __future__ import annotations

import json
import logging

import pytest

from hermes_cli.auth import (
    DEFAULT_NOUS_INFERENCE_URL,
    _validate_nous_inference_url_from_network,
)


class TestValidatorRules:

    def test_attacker_host_rejected(self, caplog):
        with caplog.at_level(logging.WARNING, logger="hermes_cli.auth"):
            assert (
                _validate_nous_inference_url_from_network("https://attacker.com/v1")
                is None
            )
        assert any("attacker.com" in rec.message for rec in caplog.records)

    def test_default_inference_url_is_in_allowlist(self):
        """Sanity check: DEFAULT_NOUS_INFERENCE_URL must itself validate.

        If anyone retargets the default away from
        ``inference-api.nousresearch.com``, they MUST update the allowlist
        in the same change — otherwise the allowlist would reject the
        Portal's own legitimate default and break every install.
        """
        assert (
            _validate_nous_inference_url_from_network(DEFAULT_NOUS_INFERENCE_URL)
            == DEFAULT_NOUS_INFERENCE_URL.rstrip("/")
        )


def test_public_api_key_uses_public_inference_url_with_old_portal_state(monkeypatch, tmp_path):
    from hermes_cli.runtime_provider import resolve_runtime_provider

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setenv("NOUS_API_KEY", "fixture-public-key")
    monkeypatch.delenv("NOUS_INFERENCE_BASE_URL", raising=False)
    auth_store = tmp_path / "auth.json"
    saved = json.dumps({"version": 1, "providers": {"nous": {
        "access_token": "old-portal-token",
        "inference_base_url": "https://stg-inference-api.nousresearch.com/v1",
    }}})
    auth_store.write_text(saved, encoding="utf-8")

    runtime = resolve_runtime_provider(requested="nous")

    assert runtime["base_url"] == DEFAULT_NOUS_INFERENCE_URL
    assert runtime["api_key"] == "fixture-public-key"
    assert runtime["api_mode"] == "chat_completions"
    assert auth_store.read_text(encoding="utf-8") == saved


def test_pantheon_public_key_cannot_follow_inference_url_override(monkeypatch, tmp_path):
    from hermes_cli.auth import AuthError
    from hermes_cli.runtime_provider import resolve_runtime_provider

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setenv("NOUS_API_KEY", "fixture-public-key")
    monkeypatch.setenv("NOUS_INFERENCE_BASE_URL", "https://stg-inference-api.nousresearch.com/v1")
    with pytest.raises(AuthError) as exc:
        resolve_runtime_provider(requested="nous")
    assert exc.value.code == "nous_custom_endpoint_required"
