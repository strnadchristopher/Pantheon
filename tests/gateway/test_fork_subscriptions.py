"""Fork subscriptions freeze their identity at the canonical session boundary."""
import base64
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch

import httpx
import pytest
from openai import OpenAI

from agent.credential_pool_plugin import external_process_pool_key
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


def quota_snapshot(a, b, *, now=1000, read=1000, weekly=(None, None), openai=None, max_used=None, max_weekly=None):
    """``a``/``b`` are Claude 1/2 used %; Claude Max has a row only when ``max_used`` is given."""
    rows = [
        subscriptions._row(key, read, subscriptions._window(used), subscriptions._window(week))
        for key, used, week in zip(("claude-1", "claude-2"), (a, b), weekly)
    ]
    if max_used is not None:
        rows.append(subscriptions._row("claude-max", read, subscriptions._window(max_used),
                                       subscriptions._window(max_weekly)))
    if openai is not None:
        rows.append(subscriptions._row(subscriptions.CODEX, read, subscriptions.UNSUPPORTED,
                                       subscriptions._window(openai)))
    return subscriptions._with_age({"accounts": rows}, now)


@pytest.mark.parametrize(("a", "b", "winner"), [
    (95, 95, subscriptions.OPENAI_ROUTE),
    (95, 94.9, "claude-2"),
    (10, 30, "claude-1"),
    (15, 15, "claude-1"),
    (None, 40, "claude-2"),
    (None, 97, subscriptions.OPENAI_ROUTE),
])
def test_auto_threshold_and_unknown(a, b, winner):
    pick = subscriptions.auto_pick(quota_snapshot(a, b))
    assert pick[0] == winner
    if winner == subscriptions.OPENAI_ROUTE:
        assert pick[1:] == ("gpt-6.2-sol", "high")
    else:
        assert pick[1:] == ("claude-opus-5-5", "medium")


def test_claude_max_is_the_default_whenever_it_has_headroom():
    # Max wins even when another seat has more 5h room.
    assert subscriptions.auto_pick(quota_snapshot(0, 0, max_used=90))[:1] == ("claude-max",)
    assert subscriptions.auto_pick(quota_snapshot(0, 0, max_used=90)) == ("claude-max", subscriptions.OPUS, "medium")


@pytest.mark.parametrize(("max_used", "max_weekly"), [(96, None), (10, 100), (None, None)])
def test_claude_max_without_headroom_falls_back_to_the_other_seats(max_used, max_weekly):
    snapshot = quota_snapshot(30, 10, max_used=max_used, max_weekly=max_weekly)
    assert subscriptions.auto_pick(snapshot)[0] == "claude-2"


def test_spent_openai_prefers_unread_claude_max_first():
    rows = [subscriptions._row(key, 1000) for key in subscriptions.CLAUDE_SEATS]
    rows.append(subscriptions._row(subscriptions.CODEX, 1000, subscriptions.UNSUPPORTED, subscriptions._window(100)))
    assert subscriptions.auto_pick(subscriptions._with_age({"accounts": rows}, 1000))[0] == "claude-max"


def test_seats_sharing_a_login_are_unbound_without_touching_the_others(fork_config, tmp_path):
    accounts = fork_config["fork_subscriptions"]["accounts"]
    accounts["claude-2"]["identity_sha256"] = accounts["claude-max"]["identity_sha256"]
    seats = dict(zip(subscriptions.CLAUDE_SEATS, subscriptions.bindings(fork_config).claude))
    assert seats["claude-max"] is seats["claude-2"] is None
    assert seats["claude-1"].directory == (tmp_path / "claude-1").resolve()
    assert list(subscriptions.LABELS)[:2] == ["claude-max", subscriptions.CODEX]


def test_both_claude_seats_out_for_the_week_fall_back_to_openai():
    # The live failure: 5-hour windows have room but both weekly allowances are spent.
    pick = subscriptions.auto_pick(quota_snapshot(42, 0, weekly=(100, 100), openai=45))
    assert pick == (subscriptions.OPENAI_ROUTE, "gpt-6.2-sol", "high")


def test_one_seat_out_for_the_week_uses_the_other():
    assert subscriptions.auto_pick(quota_snapshot(0, 60, weekly=(100, 20)))[0] == "claude-2"


def test_spent_openai_prefers_an_unread_claude_seat():
    pick = subscriptions.auto_pick(quota_snapshot(None, 97, openai=100))
    assert pick == ("claude-1", "claude-opus-5-5", "medium")


def test_everything_spent_still_opens_on_openai():
    pick = subscriptions.auto_pick(quota_snapshot(100, 100, weekly=(100, 100), openai=100))
    assert pick[0] == subscriptions.OPENAI_ROUTE


def test_expired_or_stale_quota_never_picks_claude():
    assert subscriptions.auto_pick(quota_snapshot(2, 3, now=1000 + subscriptions.TTL))[0] == subscriptions.OPENAI_ROUTE
    data = {"accounts": [subscriptions._row("claude-1", 1000, subscriptions._window(2, reset=999))]}
    assert subscriptions.auto_pick(subscriptions._with_age(data, 1000))[0] == subscriptions.OPENAI_ROUTE


def test_desktop_auto_create_opens_when_claude_is_out(fork_config, tmp_path):
    fresh = {"source": "gui", "cwd": str(tmp_path)}
    spent = quota_snapshot(30, 30, weekly=(100, 100))
    with patch.object(subscriptions, "summary", return_value=spent):
        policy = stage_desktop_route(build_policy(fresh, fork_config), fork_config, fresh)
    model = policy.config()["model"]
    assert (model["provider"], model["default"]) == (subscriptions.OPENAI_ROUTE, subscriptions.SOL)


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


def test_manual_catalog_uses_verified_seat_and_oauth_discovery(fork_config, monkeypatch):
    base_url = "https://chatgpt.com/backend-api/codex"
    claims = {"sub": "fixture-member", "https://api.openai.com/auth": {"chatgpt_account_id": "fixture-account"}}
    encoded = base64.urlsafe_b64encode(json.dumps(claims).encode()).rstrip(b"=").decode()
    token = f"eyJhbGciOiJSUzI1NiJ9.{encoded}.fixture"
    accounts = fork_config["fork_subscriptions"]["accounts"]
    accounts["openai"] = {"identity_sha256": subscriptions.identity_hash("codex:fixture-account:fixture-member")}
    claude_models = {
        "claude-max": ["claude-opus-5-5"],
        "claude-1": ["claude-sonnet-5", "claude-opus-5-5[1m]"],
        "claude-2": ["claude-sonnet-5", "claude-haiku-4-5"],
    }

    def auth(argv, *, env, **kwargs):
        assert argv[-2:] == ["auth", "status"]
        assert "ANTHROPIC_API_KEY" not in env
        return SimpleNamespace(stdout=json.dumps({
            "loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty",
            "subscriptionType": "team", "email": Path(env["CLAUDE_CONFIG_DIR"]).name,
        }))

    def discover(*, command, env, timeout):
        assert command == [sys.executable]
        assert external_process_pool_key(subscriptions.DIRECTSDK) == f"claude-config-dir:{env['CLAUDE_CONFIG_DIR']}"
        assert os.environ["CLAUDE_CONFIG_DIR"] == "/ambient-claude-login"
        return claude_models[Path(env["CLAUDE_CONFIG_DIR"]).name]

    def codex_models(url, *, headers, **kwargs):
        assert url.startswith(base_url + "/models?")
        assert headers["Authorization"] == f"Bearer {token}"
        assert headers["ChatGPT-Account-ID"] == "fixture-account"
        return httpx.Response(200, json={"models": [
            {"slug": "gpt-6.2-astra", "priority": 1, "supported_in_api": False},
            {"slug": "gpt-6.1-sol", "priority": 2},
            {"slug": "gpt-6.2-sol", "visibility": "hide"},
        ]})

    monkeypatch.setenv("ANTHROPIC_API_KEY", "fixture")
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", "/ambient-claude-login")
    monkeypatch.setattr(subscriptions.subprocess, "run", auth)
    profile = SimpleNamespace(process_command=sys.executable, process_args=(), fetch_models=discover,
                              fallback_models=(subscriptions.OPUS,))
    monkeypatch.setattr(subscriptions, "get_provider_profile", lambda name: profile)
    monkeypatch.setattr("hermes_cli.auth.resolve_codex_runtime_credentials",
                        lambda *, read_only: {"api_key": token, "base_url": base_url})
    monkeypatch.setattr(httpx, "get", codex_models)
    fork_config["fork_subscriptions"].pop("switchboard")
    rows = {row["slug"]: row["models"] for row in subscriptions.catalog(fork_config)["providers"]}
    assert {seat: rows[seat] for seat in claude_models} == claude_models
    assert "gpt-6.2-astra" in rows[subscriptions.OPENAI_ROUTE]
    assert "gpt-6.1-sol" in rows[subscriptions.OPENAI_ROUTE]
    assert subscriptions.SOL not in rows[subscriptions.OPENAI_ROUTE]

    accounts["openai"]["identity_sha256"] = subscriptions.identity_hash("different account")
    accounts["claude-2"]["identity_sha256"] = subscriptions.identity_hash("different seat")
    rows = {row["slug"]: row["models"] for row in subscriptions.catalog(fork_config)["providers"]}
    assert rows[subscriptions.OPENAI_ROUTE] == rows["claude-2"] == []


@pytest.fixture
def switchboard_inventory(fork_config, monkeypatch):
    def controls(thinking, effort, *, status="reviewed"):
        return {"thinking": thinking, "effort": effort, "legacy_openai_controls": False,
                "status": status, "future_field": "ignored"}

    ornith = controls(["auto", "off"], ["auto"])

    def models(url, **kwargs):
        assert url.endswith("/v1/models")
        assert kwargs["headers"]["X-Inference-Task"] == "hermes.chat"
        return httpx.Response(200, request=httpx.Request("GET", url), json={"data": [
            {"id": "local", "owned_by": "bonsai", "resolved": {"backend": "bonsai", "model": "ornith"},
             "capabilities": ornith},
            {"id": "bonsai/ornith", "owned_by": "bonsai", "capabilities": ornith},
            {"id": "ollama/qwen3:8b", "owned_by": "ollama",
             "capabilities": controls(["auto", "off", "on"], ["auto", "medium", "high", "future"])},
            {"id": "ollama/gemma3:4b", "owned_by": "ollama",
             "capabilities": controls(["auto", "off"], ["auto", "high"], status="unknown")},
            {"id": "bonsai/unrelated", "owned_by": "shiva-a380"},
            {"id": "bonsai/hidden", "owned_by": "bonsai", "hidden": True},
        ]})

    monkeypatch.setattr(httpx, "get", models)
    monkeypatch.setattr(subscriptions, "get_provider_profile", lambda name: None)


def test_switchboard_catalog_preserves_controls_for_exact_ids(fork_config, switchboard_inventory):
    from tui_gateway.contracts.config_free_tier_control import ModelOptionsResult

    catalog = ModelOptionsResult.model_validate(subscriptions.catalog(fork_config)).model_dump(mode="json")
    row = catalog["providers"][-1]
    assert row["slug"] == subscriptions.SWITCHBOARD
    assert row["models"] == ["local", "bonsai/ornith", "ollama/qwen3:8b", "ollama/gemma3:4b"]
    caps = row["capabilities"]
    assert caps is not None
    assert caps["local"] == caps["bonsai/ornith"]
    assert caps["local"]["switchboard_controls"] == {
        "effort": ["auto"], "thinking": ["auto", "off"], "legacy_openai_controls": False}
    assert caps["ollama/qwen3:8b"]["switchboard_controls"]["effort"] == ["auto", "medium", "high"]
    assert caps["ollama/gemma3:4b"]["switchboard_controls"]["effort"] == ["auto"]
    assert not caps["ollama/gemma3:4b"]["reasoning"]


@pytest.mark.parametrize(("model", "inherited", "picked", "expected"), [
    ("local", "medium", None, {}),
    ("bonsai/ornith", None, None, {}),
    ("ollama/qwen3:8b", None, None, {}),
    ("local", None, "none", {"thinking": "off"}),
    ("ollama/qwen3:8b", None, "high", {"effort": "high"}),
    ("ollama/qwen3:8b", None, "switchboard-on", {"thinking": "on"}),
    ("ollama/qwen3:8b", "high", "switchboard-auto", {"thinking": "auto", "effort": "auto"}),
    ("ollama/gemma3:4b", None, "high", {}),
])
def test_first_switchboard_request_serializes_only_supported_controls(
    fork_config, switchboard_inventory, tmp_path, monkeypatch, model, inherited, picked, expected,
):
    from agent.client_lifecycle import fork_transport_headers
    from run_agent import AIAgent

    monkeypatch.setattr("agent.context_compressor.get_model_context_length", lambda *args, **kwargs: 128_000)
    if inherited:
        fork_config["agent"] = {"reasoning_effort": inherited}
    params = {"source": "gui", "cwd": str(tmp_path), "model": model, "provider": subscriptions.SWITCHBOARD}
    if picked:
        params["reasoning"] = picked
    policy = stage_desktop_route(build_policy(params, fork_config), fork_config, params)
    runtime = worker_route(policy, {"api_key": None})
    assert runtime["base_url"] == "http://127.0.0.1:6231/v1"
    assert runtime["fallback_model"] is None
    agent = AIAgent(model=model, **runtime, reasoning_config=policy.reasoning_config,
                    enabled_toolsets=[], quiet_mode=True, skip_memory=True, skip_context_files=True)
    try:
        request = agent._build_api_kwargs([{"role": "user", "content": "fixture"}])
    finally:
        agent.close()

    def capture(outgoing):
        assert outgoing.headers["X-Inference-Task"] == "hermes.chat"
        assert "authorization" not in outgoing.headers
        assert outgoing.url.path == "/v1/chat/completions"
        body = json.loads(outgoing.content)
        assert body["model"] == model
        assert {key: body[key] for key in ("effort", "thinking") if key in body} == expected
        assert not body.keys() & {"reasoning", "reasoning_effort", "think", "thinking_config", "_switchboard_controls"}
        return httpx.Response(200, json={"id": "fixture", "choices": []})

    kwargs = {"base_url": runtime["base_url"], "api_key": runtime["api_key"]}
    assert fork_transport_headers(SimpleNamespace(requested_provider=subscriptions.SWITCHBOARD), kwargs)
    with OpenAI(**kwargs, max_retries=0, http_client=httpx.Client(transport=httpx.MockTransport(capture))) as client:
        client.chat.completions.create(**request)
    with pytest.raises(ValueError, match="registered Archie"):
        route_runtime(policy, policy.config(), "bonsai/unrelated", None)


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


@pytest.mark.usefixtures("authority_cwd_in_tmp")
def test_fork_quota_rpc_reads_the_socket_bound_profile(
    tmp_path, monkeypatch, fork_config, switchboard_inventory,
):
    import asyncio

    from tests.gateway.test_session_create_tier_cwd import _owner

    fork_config["fork_subscriptions"]["accounts"]["antigravity-cli"] = {}
    monkeypatch.setattr(subscriptions, "_codex", lambda bound: {"base_url": "unused", "api_key": "fixture"})
    monkeypatch.setattr(subscriptions, "_fetch_codex_account_usage_read_only", lambda *_: SimpleNamespace(raw={
        "rate_limit": {
            "primary_window": {"limit_window_seconds": 604800, "used_percent": 61},
            "secondary_window": {"limit_window_seconds": 18000, "used_percent": 17},
        },
    }))

    def claude_usage(key, _seat, now):
        short, week = {"claude-max": (5, 50), "claude-1": (9, 29)}.get(key, (21, 44))
        return subscriptions._row(key, now, subscriptions._window(short), subscriptions._window(week))

    monkeypatch.setattr(subscriptions, "_claude", claude_usage)
    monkeypatch.setattr(subscriptions, "_antigravity", lambda now: subscriptions._agy_row(now, {
        "command": {"data": {"groups": [{"label": "Gemini Models", "buckets": [
            {"window": "weekly", "remaining_fraction": 0.37}, {"window": "5h", "remaining_fraction": 0.82},
        ]}]}},
    }))

    async def exercise():
        root = tmp_path / ".hermes"
        home = root / "profiles" / "inference"
        store, _, _, owner = _owner(home, monkeypatch, fork_config)
        monkeypatch.setenv("HERMES_HOME", str(root))

        async def rpc(method, **params):
            frame = {"id": 1, "method": method, "params": params}
            return await owner.dispatch(frame)

        try:
            # "default" on Desktop can be the default route of a saved connection.
            # In a wire profile field it instead selects the backend's root home.
            refused = await rpc("fork.subscriptions", profile="default")
            assert refused["error"]["data"]["reason"] == "profile_mismatch"
            result = (await rpc("fork.subscriptions"))["result"]
            assert [row["id"] for row in result["accounts"]] == list(subscriptions.LABELS)
            values = [(row["five_hour"].get("remaining_pct"), row["weekly"].get("remaining_pct"))
                      for row in result["accounts"]]
            assert values == [(95, 50), (83, 39), (91, 71), (79, 56), (82, 37)]
        finally:
            await owner.close()
            store.close_all_db_handles()

    loop = asyncio.get_event_loop()
    loop.run_until_complete(asyncio.wait_for(exercise(), timeout=30))
