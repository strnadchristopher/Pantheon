"""Fork subscriptions freeze their identity at the canonical session boundary."""
from concurrent.futures import ThreadPoolExecutor
import json
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch

import httpx
import pytest
from openai import OpenAI

from gateway.session_policy import build_policy
from gateway.session_subscriptions import stage_desktop_route
from gateway.session_worker_construct import route_runtime, worker_route
from hermes_cli import fork_subscriptions as subscriptions


@pytest.fixture
def fork_config(tmp_path):
    for key in subscriptions.CLAUDE_SEATS:
        (tmp_path / key).mkdir()
    return {"fork_subscriptions": {"enabled": True, "accounts": {
        key: {"directory": str(tmp_path / key), "identity_sha256": subscriptions.identity_hash(key)}
        for key in subscriptions.CLAUDE_SEATS
    }, "switchboard": {"base_url": "http://127.0.0.1:6231/v1", "engines": ["bonsai", "ollama", "shiva-a380"]}},
            "model": {"default": "profile-model", "provider": "openai"},
            "fallback_providers": [{"provider": "openai", "model": "profile-model"}]}


def quota_snapshot(a, b, *, now=1000, read=1000):
    return subscriptions._with_age({"accounts": [
        subscriptions._row(key, read, subscriptions._window(used))
        for key, used in zip(subscriptions.CLAUDE_SEATS, (a, b))
    ]}, now)


@pytest.mark.parametrize(("a", "b", "winner"), [
    (95, 95, subscriptions.OPENAI_ROUTE),
    (95, 94.9, "claude-2"),
    (10, 30, "claude-1"),
    (15, 15, "claude-1"),
    (None, 40, "claude-2"),
    (None, 97, None),
])
def test_auto_threshold_and_unknown(a, b, winner):
    pick = subscriptions.auto_pick(quota_snapshot(a, b))
    assert (pick[0] if pick else None) == winner
    if winner == subscriptions.OPENAI_ROUTE:
        assert pick[1:] == ("gpt-6.2-sol", "high")
    elif winner:
        assert pick[1:] == ("claude-opus-5-5", "medium")


def test_expired_or_stale_quota_cannot_pick_an_account():
    assert subscriptions.auto_pick(quota_snapshot(2, 3, now=1000 + subscriptions.TTL)) is None
    data = {"accounts": [subscriptions._row("claude-1", 1000, subscriptions._window(2, reset=999))]}
    assert subscriptions.auto_pick(subscriptions._with_age(data, 1000)) is None


def test_canonical_create_and_worker_share_independent_pins(fork_config, tmp_path):
    fresh = {"source": "gui", "cwd": str(tmp_path)}
    manual = {**fresh, "model": subscriptions.OPUS, "provider": "claude-2", "reasoning": "high"}
    auto_policy = build_policy(fresh, fork_config)
    manual_policy = build_policy(manual, fork_config)
    with patch.object(subscriptions, "summary", return_value=quota_snapshot(20, 40)):
        auto_policy = stage_desktop_route(auto_policy, fork_config, fresh)
        manual_policy = stage_desktop_route(manual_policy, fork_config, manual)
    assert auto_policy.config()["agent"]["reasoning_effort"] == "medium"
    assert manual_policy.config()["agent"]["reasoning_effort"] == "high"
    assert auto_policy.request_json == build_policy(fresh, fork_config).request_json
    cli = tmp_path / "claude-test-cli.py"
    cli.write_text(
        "import json, os, pathlib, sys\n"
        "assert sys.argv[1:] == ['auth', 'status']\n"
        "assert 'ANTHROPIC_API_KEY' not in os.environ\n"
        "seat = pathlib.Path(os.environ['CLAUDE_CONFIG_DIR']).name\n"
        "print(json.dumps(dict(loggedIn=True, authMethod='claude.ai', apiProvider='firstParty',"
        " subscriptionType='team', email=seat)))\n", encoding="utf-8")
    profile = SimpleNamespace(process_command=sys.executable, base_url="process://claude", process_args=(str(cli),))
    with patch.object(subscriptions, "get_provider_profile", return_value=profile), ThreadPoolExecutor(max_workers=2) as pool:
        first, second = list(pool.map(lambda policy: worker_route(policy, {"api_key": None}),
                                      (auto_policy, manual_policy)))
    assert first["provider"] == second["provider"] == subscriptions.DIRECTSDK
    assert first["requested_provider"] == "claude-1"
    assert second["requested_provider"] == "claude-2"
    assert first["api_key"] == f"claude-config-dir:{tmp_path / 'claude-1'}"
    assert second["api_key"] == f"claude-config-dir:{tmp_path / 'claude-2'}"
    assert first["fallback_model"] is second["fallback_model"] is None
    assert not first["credential_pool"] and not second["credential_pool"]


def test_actual_chat_request_uses_switchboard_task_header(fork_config, tmp_path, monkeypatch):
    from agent.client_lifecycle import fork_transport_headers
    from agent.transports.chat_completions import ChatCompletionsTransport
    def models(url, **kwargs):
        assert url.endswith("/v1/models")
        assert kwargs["headers"]["X-Inference-Task"] == "hermes.chat"
        return httpx.Response(200, request=httpx.Request("GET", url), json={"data": [
            {"id": "bonsai/engine-model", "owned_by": "bonsai"},
            {"id": "native-ollama-model", "owned_by": "ollama"},
            {"id": "bonsai/unrelated", "owned_by": "shiva-a380"},
        ]})

    monkeypatch.setattr(subscriptions.httpx, "get", models)
    assert subscriptions.catalog(fork_config)["providers"][-1] == {
        "slug": subscriptions.SWITCHBOARD, "name": "Local Inference (Archie)",
        "models": ["bonsai/engine-model", "native-ollama-model"]}
    params = {"source": "gui", "cwd": str(tmp_path),
              "model": "bonsai/engine-model", "provider": subscriptions.SWITCHBOARD}
    policy = stage_desktop_route(build_policy(params, fork_config), fork_config, params)
    config, model = policy.effective()
    runtime, fallback = route_runtime(policy, config, model, None)
    request = ChatCompletionsTransport().build_kwargs(
        model, [{"role": "user", "content": "fixture"}],
        request_overrides=runtime["request_overrides"])
    assert runtime["base_url"] == "http://127.0.0.1:6231/v1"
    assert request["extra_headers"]["X-Inference-Task"] == "hermes.chat"
    assert fallback is None

    def capture(outgoing):
        assert outgoing.headers["X-Inference-Task"] == "hermes.chat"
        assert "authorization" not in outgoing.headers
        assert outgoing.url.path == "/v1/chat/completions"
        return httpx.Response(200, json={"id": "fixture", "choices": []})

    kwargs = {"base_url": runtime["base_url"], "api_key": runtime["api_key"]}
    assert fork_transport_headers(SimpleNamespace(requested_provider=subscriptions.SWITCHBOARD), kwargs)
    with OpenAI(**kwargs, http_client=httpx.Client(transport=httpx.MockTransport(capture))) as client:
        client.chat.completions.create(**request)
    with pytest.raises(ValueError, match="registered Archie"):
        route_runtime(policy, config, "bonsai/unrelated", None)


def test_agy_official_usage_keeps_model_groups_separate(monkeypatch):
    payload = {"command": {"data": {"groups": [
        {"label": "Claude Models", "buckets": [
            {"window": "5h", "remaining_fraction": 0, "reset_time": "2026-12-06T21:00:00Z"},
        ]},
        {"label": "Gemini Models", "buckets": [
            {"window": "weekly", "remaining_fraction": 0.875, "reset_time": "2026-12-12T18:00:00Z"},
            {"window": "5h", "remaining_fraction": 0.25, "reset_time": "2026-12-06T22:00:00Z"},
        ]},
    ]}}}
    monkeypatch.setattr(subscriptions, "locate_command", lambda name: SimpleNamespace(command=["agy"]))
    monkeypatch.setenv("GOOGLE_API_KEY", "fixture")

    def usage(argv, **kwargs):
        assert argv == ["agy", "usage", "--json"]
        assert kwargs["stdin"] == subprocess.DEVNULL
        assert "GOOGLE_API_KEY" not in kwargs["env"]
        return SimpleNamespace(stdout=json.dumps(payload))

    monkeypatch.setattr(subscriptions.subprocess, "run", usage)
    observed = 1796587200  # 2026-12-06 20:00 UTC
    row = subscriptions._antigravity(observed)
    assert row["bucket_label"] == "Gemini Models"
    assert "cannot verify" in row["identity_note"]
    assert row["five_hour"]["remaining_pct"] == 25
    assert row["weekly"]["remaining_pct"] == 87.5
    assert row["groups"][0]["five_hour"]["remaining_pct"] == 0
    assert row["groups"][0]["weekly"] == {"status": "unknown"}
    expired = subscriptions._with_age({"accounts": [row]}, observed + subscriptions.TTL)["accounts"][0]
    assert expired["weekly"]["status"] == expired["groups"][0]["five_hour"]["status"] == "stale"
    reset = row["five_hour"]["resets_at"]
    expired = subscriptions._with_age({"accounts": [{**row, "observed_at": reset - 1}]}, reset)["accounts"][0]
    assert expired["five_hour"]["status"] == "stale"
    assert expired["weekly"]["status"] == "known"


@pytest.mark.parametrize("command", [[], ["agy"]])
def test_agy_missing_or_unavailable_is_unknown(monkeypatch, command):
    monkeypatch.setattr(subscriptions, "locate_command", lambda name: SimpleNamespace(command=command))

    def unavailable(argv, **kwargs):
        raise subprocess.CalledProcessError(1, argv, stderr="fixture account error")

    monkeypatch.setattr(subscriptions.subprocess, "run", unavailable)
    row = subscriptions._antigravity(1000)
    assert row["five_hour"] == row["weekly"] == {"status": "unknown"}
    assert row["groups"] == []
