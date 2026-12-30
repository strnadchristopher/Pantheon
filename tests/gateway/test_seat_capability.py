"""A model never runs on a Claude seat whose plan refuses it, on any path that pairs a model with a seat.

The live failure (Dec 21): Fable 5.2 picked on a chat pinned to a seat without usage credits failed the
turn with "Usage credits are required for this model", although Claude Max runs Fable. Every seat lists
Fable in its live catalog, the pinned seat runs without a credential pool or fallback chain, and nothing
remembered the refusal. These tests pin the gateway as the seat authority and the in-turn recovery.
"""
import asyncio
from types import SimpleNamespace

import pytest

from agent.error_classifier import FailoverReason, classify_api_error
from gateway.session_policy import build_policy
from gateway import session_subscriptions
from gateway.session_subscriptions import stage_desktop_route
from gateway.session_worker_construct import route_runtime
from hermes_cli import fork_subscriptions as subscriptions
from hermes_cli import seat_capability as seats
from persistence.core.errors import AuthorityRefusal

FABLE = "claude-fable-5-2"
REFUSAL = ("Incomplete upstream response (first upstream attempt: status 429, capture incomplete, native retries "
           "denied: 0, upstream said: Usage credits are required for this model.): You're out of usage credits. "
           "Switch to another model, or manage usage credits at https://claude.ai/admin-settings/usage, to continue.")


@pytest.fixture
def fork_config(tmp_path, monkeypatch):
    for key in subscriptions.CLAUDE_SEATS:
        (tmp_path / key).mkdir()
    config = {"fork_subscriptions": {"enabled": True, "accounts": {
        key: {"directory": str(tmp_path / key), "identity_sha256": subscriptions.identity_hash(key)}
        for key in subscriptions.CLAUDE_SEATS}},
        "model": {"default": "profile-model", "provider": "openai"}}
    # Live discovery: every seat lists Fable, including the seats whose plan refuses it.
    monkeypatch.setattr(subscriptions, "_claude_models", lambda seat: [subscriptions.OPUS, FABLE + "[1m]"])
    monkeypatch.setattr(subscriptions, "_codex_catalog", lambda bound: ([], {}))
    monkeypatch.setattr(subscriptions, "_local_models", lambda bound: {})
    subscriptions.catalog(config, refresh=True)
    # No fresh quota reading: ranking falls back to seat order.
    monkeypatch.setattr(subscriptions, "_cached", lambda *a, **k: None)
    monkeypatch.setattr(subscriptions, "pinned_runtime", _fake_runtime)
    return config


def _fake_runtime(provider, config, model):
    if provider not in subscriptions.ROUTES:
        return None
    return {"provider": subscriptions.DIRECTSDK, "requested_provider": provider, "base_url": "process://claude",
            "api_key": f"claude-config-dir:/seats/{provider}", "api_mode": "chat_completions"}


def _fable_refused_on(*refusing):
    for seat in refusing:
        seats.record_refusal(seat, FABLE + "[1m]")


def test_a_refusal_is_learned_per_base_model_and_expires():
    seats.record_refusal("claude-1", FABLE + "[1m]", now=1000)
    assert not seats.can_run("claude-1", FABLE, now=1001)
    assert not seats.can_run("claude-1", FABLE + "[1m]", now=1001)
    assert seats.can_run("claude-1", subscriptions.OPUS, now=1001)
    assert seats.can_run("claude-max", FABLE, now=1001)
    assert seats.can_run("claude-1", FABLE, now=1000 + seats.REFUSAL_TTL_S + 1)


def test_the_catalog_marks_a_learned_refusal_unavailable(fork_config):
    _fable_refused_on("claude-1")
    rows = {row["slug"]: row for row in subscriptions.catalog(fork_config)["providers"]}
    assert rows["claude-1"]["unavailable_models"] == [FABLE + "[1m]"]
    assert rows["claude-max"]["unavailable_models"] == []


def test_a_new_chat_picked_on_a_refusing_seat_opens_on_the_seat_that_runs_the_model(fork_config, tmp_path):
    _fable_refused_on("claude-1", "claude-2")
    params = {"source": "gui", "cwd": str(tmp_path), "model": FABLE, "provider": "claude-1"}
    policy = stage_desktop_route(build_policy(params, fork_config), fork_config, params)
    assert policy.config()["model"]["provider"] == "claude-max"
    assert policy.model == FABLE


def test_no_seat_runs_the_model_says_so_in_one_sentence(fork_config, tmp_path):
    _fable_refused_on(*subscriptions.CLAUDE_SEATS)
    params = {"source": "gui", "cwd": str(tmp_path), "model": FABLE, "provider": "claude-max"}
    with pytest.raises(AuthorityRefusal) as refused:
        stage_desktop_route(build_policy(params, fork_config), fork_config, params)
    assert "Fable 5.2" in refused.value.detail and "Opus 5.5" in refused.value.detail


def test_a_mid_chat_pick_on_a_refusing_seat_commits_the_capable_seat(fork_config):
    _fable_refused_on("claude-2")
    result = session_subscriptions.switch_result(FABLE, "claude-2", fork_config, "claude-2")
    assert result.success and result.target_provider == "claude-max" and result.new_model == FABLE
    # A seat that runs the model is kept as picked: no needless move.
    kept = session_subscriptions.switch_result(subscriptions.OPUS, "claude-2", fork_config, "claude-2")
    assert kept.target_provider == "claude-2"


def test_every_turn_resolves_a_capable_seat_and_says_so_once(fork_config):
    """Resume, a config default, phone, messaging and workers all resolve through ``route_runtime``."""
    frozen = {**fork_config, "model": {"provider": "claude-1", "default": FABLE}}
    policy = SimpleNamespace(request_json="{}")
    runtime, _ = route_runtime(policy, frozen, FABLE, None)
    assert runtime["requested_provider"] == "claude-1" and "seat_note" not in runtime
    _fable_refused_on("claude-1")
    runtime, _ = route_runtime(policy, frozen, FABLE, None)
    assert runtime["requested_provider"] == "claude-max"
    assert runtime["seat_note"] == "Switched to Claude Max for Fable 5.2"
    # Warm path: a model the seat runs stays exactly where it is.
    runtime, _ = route_runtime(policy, {**frozen, "model": {"provider": "claude-1", "default": subscriptions.OPUS}},
                               subscriptions.OPUS, None)
    assert runtime["requested_provider"] == "claude-1"


def test_a_quota_switch_keeps_the_chat_model_on_seats_that_run_it(fork_config, monkeypatch):
    _fable_refused_on("claude-1")
    rows = [subscriptions._row(key, 1000) for key in subscriptions.CLAUDE_SEATS]
    monkeypatch.setattr(subscriptions, "summary", lambda config, **k: {"accounts": rows})
    monkeypatch.setattr(subscriptions, "_cached_catalog", lambda *a, **k: SimpleNamespace(
        verified_models={key: [subscriptions.OPUS, FABLE] for key in subscriptions.CLAUDE_SEATS},
        models={key: [subscriptions.OPUS, FABLE] for key in subscriptions.CLAUDE_SEATS}))
    found = session_subscriptions.usable_routes(fork_config, exclude={"claude-max"}, model=FABLE)
    assert [(item["route"], item["model"]) for item in found] == [("claude-2", FABLE)]


def test_auto_frontier_moves_to_the_seat_with_fable_or_steps_down(fork_config):
    from agent.auto_route import pick_route
    from gateway.session_assist import _capable_choice
    offered = {key: [subscriptions.OPUS, FABLE] for key in subscriptions.CLAUDE_SEATS}
    seat = ("claude-1", subscriptions.OPUS, "medium")
    _fable_refused_on("claude-1")
    choice = _capable_choice(fork_config, pick_route("frontier", seat, offered), seat, offered)
    assert (choice.provider, choice.model) == ("claude-max", FABLE)
    _fable_refused_on("claude-max", "claude-2")
    choice = _capable_choice(fork_config, pick_route("frontier", seat, offered), seat, offered)
    assert (choice.provider, choice.model, choice.tier) == ("claude-1", subscriptions.OPUS, "hard")


class _Err(Exception):
    def __init__(self, status, message, body=None):
        self.status_code = status
        self.body = body
        super().__init__(message)


@pytest.mark.parametrize("error", [
    _Err(429, REFUSAL),
    _Err(429, "Request refused", {"error": {"code": "credits_required", "message": "Request refused"}}),
])
def test_the_seat_refusal_is_a_model_entitlement(error):
    verdict = classify_api_error(error, provider=subscriptions.DIRECTSDK, model=FABLE)
    assert verdict.reason == FailoverReason.model_entitlement


def test_an_in_turn_refusal_moves_the_same_request_to_a_capable_seat(fork_config, monkeypatch):
    from agent import seat_failover
    from agent.turn_retry_state import TurnRetryState
    monkeypatch.setattr(seat_failover, "_config", lambda: fork_config)
    swapped = []
    agent = SimpleNamespace(
        provider=subscriptions.DIRECTSDK, requested_provider="claude-1", model=FABLE + "[1m]",
        api_key="claude-config-dir:/seats/claude-1",
        _primary_runtime={"api_key": "claude-config-dir:/seats/claude-1", "requested_provider": "claude-1",
                          "client_kwargs": {"api_key": "claude-config-dir:/seats/claude-1"}},
        _swap_credential=lambda entry: swapped.append(entry.access_token) or True,
        _turn_display_kind=None, _emit_status_kind=lambda *a, **k: None,
    )
    verdict = classify_api_error(_Err(429, REFUSAL), provider=subscriptions.DIRECTSDK, model=agent.model)
    retry = TurnRetryState()
    assert seat_failover.try_seat_failover(agent, verdict, retry)
    assert swapped == ["claude-config-dir:/seats/claude-max"]
    assert agent.requested_provider == "claude-max"
    assert agent._primary_runtime["requested_provider"] == "claude-max"
    assert agent._seat_switch_note == "Switched to Claude Max for Fable 5.2"
    assert not seats.can_run("claude-1", FABLE)  # learned for the next turn and the picker
    # Once per request: a second refusal is reported, not bounced around.
    assert not seat_failover.try_seat_failover(agent, verdict, retry)


def test_other_failures_and_non_seat_routes_never_move_seats(fork_config, monkeypatch):
    from agent import seat_failover
    from agent.turn_retry_state import TurnRetryState
    monkeypatch.setattr(seat_failover, "_config", lambda: fork_config)
    agent = SimpleNamespace(requested_provider="claude-1", model=FABLE)
    throttle = classify_api_error(_Err(429, "Rate limit exceeded"), provider=subscriptions.DIRECTSDK, model=FABLE)
    assert not seat_failover.try_seat_failover(agent, throttle, TurnRetryState())
    entitled = classify_api_error(_Err(429, REFUSAL), provider=subscriptions.DIRECTSDK, model=FABLE)
    other = SimpleNamespace(requested_provider="fork-openai", model=FABLE)
    assert not seat_failover.try_seat_failover(other, entitled, TurnRetryState())
    assert seats.can_run("claude-1", FABLE)


def test_note_names_read_as_product_names():
    assert seats.model_name("claude-opus-5-5[1m]") == "Opus 5.5"
    assert seats.model_name("claude-sonnet-4-5-20250929") == "Sonnet 4.5"
    assert seats.switch_note("claude-max", FABLE) == "Switched to Claude Max for Fable 5.2"
