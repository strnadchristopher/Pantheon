"""Provider discovery and request budgets share live, profile-scoped model metadata."""

import json
import threading
from types import SimpleNamespace

import pytest

from agent import models_dev
from hermes_cli import models
from hermes_constants import reset_hermes_home_override, set_hermes_home_override


MODEL = "gpt-fixture-unseen"
BASE = "https://api.openai.com/v1"


class RegistryResponse:
    status_code = 200
    headers = {}

    def __init__(self, body):
        self.body = body

    def raise_for_status(self):
        pass

    def iter_content(self, chunk_size):
        yield json.dumps(self.body).encode()

    def close(self):
        pass


def registry(context=200_000, input_limit=100_000, output_limit=32_000):
    return {
        "openai": {
            "models": {
                MODEL: {
                    "id": MODEL,
                    "tool_call": True,
                    "reasoning": True,
                    "modalities": {"output": ["text"]},
                    "limit": {
                        "context": context,
                        "input": input_limit,
                        "output": output_limit,
                    },
                }
            }
        }
    }


def test_running_discovery_and_wire_budget_survive_invalid_and_offline_feeds(
    monkeypatch, tmp_path
):
    from agent.chat_completion_helpers import _build_chat_completions_kwargs
    from agent.context_compressor import ContextCompressor
    from agent.transports.chat_completions import ChatCompletionsTransport

    home = tmp_path / "profile-a"
    home.mkdir()
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setattr(
        models,
        "_provider_env",
        lambda name: "fixture-key" if name == "OPENAI_API_KEY" else "",
    )
    monkeypatch.setattr(models, "_openai_discovery_base_url", lambda provider: BASE)
    monkeypatch.setattr(
        models, "fetch_api_models", lambda key, base: [MODEL, "unknown-audio"]
    )
    monkeypatch.setattr(models, "_configured_relay_base_url", lambda *a, **k: "")
    monkeypatch.setattr(
        "agent.chat_completion_helpers._provider_preferences_for_agent",
        lambda agent: {},
    )
    body = registry()
    entered, release = threading.Event(), threading.Event()

    def fetch(*args, **kwargs):
        entered.set()
        assert release.wait(5)
        return RegistryResponse(body)

    monkeypatch.setattr(models_dev.requests, "get", fetch)
    assert MODEL not in models.provider_model_ids("openai")
    models_dev.warm_models_dev()
    assert entered.wait(5)
    assert models_dev.fetch_models_dev(allow_network=False) == {}
    release.set()
    for thread in threading.enumerate():
        if thread.name == "models-dev-refresh":
            thread.join(timeout=5)
            assert not thread.is_alive()
    assert models.cached_provider_model_ids("openai", non_blocking=True) == []
    for thread in threading.enumerate():
        if thread.name.startswith("model-cache-swr-openai"):
            thread.join(timeout=5)
            assert not thread.is_alive()
    assert models.cached_provider_model_ids("openai", non_blocking=True) == [MODEL]

    def verify_budget(context, prompt_limit, completion_limit):
        compressor = ContextCompressor(
            model=MODEL, provider="openai", base_url=BASE, quiet_mode=True
        )
        assert compressor.context_length == context
        assert (
            compressor.threshold_tokens
            == ContextCompressor._compute_threshold_tokens(
                prompt_limit, compressor.threshold_percent
            )
        )
        transport = ChatCompletionsTransport()
        agent = SimpleNamespace(
            model=MODEL,
            provider="openai",
            base_url=BASE,
            _base_url_hostname="api.openai.com",
            context_compressor=compressor,
            api_key=compressor.api_key,
            max_tokens=90_000,
            session_id="fixture",
            _get_transport=lambda: transport,
            _is_qwen_portal=lambda: False,
            _is_openrouter_url=lambda: False,
            _base_url_lower=BASE,
            _reasoning_endpoint_profile=lambda: None,
            _ollama_num_ctx=None,
            _prepare_messages_for_non_vision_model=lambda messages: messages,
            _resolved_api_call_timeout=lambda: 10,
            _supports_reasoning_extra_body=lambda: False,
            _max_tokens_param=lambda count: {"max_completion_tokens": count},
            openrouter_min_coding_score=None,
        )
        kwargs = _build_chat_completions_kwargs(
            agent, [{"role": "user", "content": "fixture"}], [], None, {}, ""
        )
        assert (
            kwargs.get("max_completion_tokens", kwargs.get("max_tokens"))
            == completion_limit
        )

        return agent

    active = verify_budget(200_000, 100_000, 32_000)
    body = registry(context=400_000, input_limit=220_000, output_limit=48_000)
    models_dev.fetch_models_dev(force_refresh=True)
    from agent.model_request_budget import _catalog_request_output

    assert _catalog_request_output(active, 90_000) == 32_000
    assert _catalog_request_output(active, None) is None
    verify_budget(400_000, 220_000, 48_000)
    body = registry(output_limit=True)
    models_dev.fetch_models_dev(force_refresh=True)

    def offline(*args, **kwargs):
        raise OSError("fixture offline")

    models_dev._registry_state.cache_clear()
    monkeypatch.setattr(models_dev.requests, "get", offline)
    models_dev.fetch_models_dev(force_refresh=True)
    verify_budget(400_000, 220_000, 48_000)
    assert (
        models_dev.exact_model_limits("openai", MODEL, "https://relay.example/v1")
        is None
    )
    assert models_dev.exact_model_limits("openai-codex", MODEL, BASE) is None

    other = tmp_path / "profile-b"
    other.mkdir()
    token = set_hermes_home_override(other)
    try:
        assert models_dev.fetch_models_dev(allow_network=False) == {}
        assert MODEL not in models.provider_model_ids("openai")
    finally:
        reset_hermes_home_override(token)


def test_nous_public_api_requires_explicit_selection_and_never_redeems_legacy_client(
    monkeypatch,
):
    from hermes_cli import auth_nous, runtime_provider
    from hermes_cli.auth_constants import AuthError, DEFAULT_NOUS_CLIENT_ID

    monkeypatch.setattr(
        "agent.secret_scope.get_secret",
        lambda name: "fixture-key" if name == "NOUS_API_KEY" else "",
    )
    monkeypatch.setattr(runtime_provider, "_get_model_config", dict)
    monkeypatch.setattr(runtime_provider, "_named_custom_rung", lambda *a: None)
    monkeypatch.setattr(runtime_provider, "_local_endpoint_bypass", lambda *a: None)
    monkeypatch.setattr(runtime_provider, "resolve_provider", lambda *a, **k: "nous")

    route = next(
        item
        for item in runtime_provider._ladder_rungs("nous", None, None, MODEL)
        if item
    )
    assert (route["api_mode"], route["api_key"]) == ("chat_completions", "fixture-key")
    with pytest.raises(AuthError, match="Select Nous explicitly"):
        list(runtime_provider._ladder_rungs("auto", None, None, MODEL))
    with pytest.raises(AuthError, match="independent Nous OAuth"):
        auth_nous.refresh_nous_oauth_from_state({"client_id": DEFAULT_NOUS_CLIENT_ID})
