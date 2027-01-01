"""A Claude seat whose plan refuses the model hands the same request to a seat that runs it.

A pinned subscription seat runs without a credential pool and without a fallback chain (a different
seat or provider bills differently, so nothing moves a chat silently). That left a plan refusal
(Fable on a seat without usage credits: ``credits_required``, classified ``model_entitlement``) as a
failed turn even when another of the user's seats runs the model. Here the refusal is learned
(``hermes_cli.seat_capability.record_refusal``), the agent's login selector moves to a capable seat
in place (same DirectSDK transport, same model, same messages), and the request is sent again once.
The user sees one quiet line; the gateway persists the move on the chat's next message.
"""
from __future__ import annotations

import logging
from types import SimpleNamespace
from typing import Any

from agent.error_classifier import FailoverReason

logger = logging.getLogger(__name__)

#: Refusals another seat can fix: the plan lacks the model, or the seat does not serve it.
SEAT_REASONS = frozenset({FailoverReason.model_entitlement, FailoverReason.model_not_found})


def _config() -> dict:
    from hermes_cli.config import load_config
    return load_config()


def try_seat_failover(agent: Any, classified: Any, retry_state: Any) -> bool:
    """True when the agent now runs on another seat and the request should be sent again."""
    from hermes_cli import fork_subscriptions as subscriptions
    seat = str(getattr(agent, "requested_provider", "") or "")
    if (getattr(classified, "reason", None) not in SEAT_REASONS or seat not in subscriptions.CLAUDE_SEATS
            or getattr(retry_state, "seat_failover_done", False)):
        return False
    retry_state.seat_failover_done = True  # once per request: a second refusal is a real failure
    model = str(getattr(agent, "model", "") or "")
    from hermes_cli import seat_capability
    seat_capability.record_refusal(seat, model)
    from gateway.session_subscriptions import active_thread_config, thread_login_fixed
    try:
        if (config := active_thread_config()) is not None:
            configured_provider = (config.get('model') or {}).get('provider')
            runtime = subscriptions.thread_runtime(
                seat, config, model, for_turn=True, exclude=(seat,),
                fixed_login=thread_login_fixed(config, configured_provider, model),
            )
        else:
            config = _config()
            choice = seat_capability.seat_for(config, model, seat)
            if choice is None or not choice.switched:
                return False
            runtime = subscriptions.pinned_runtime(choice.seat, config, model)
    except Exception:  # health: allow BLE001 -- no capable seat: the turn reports the refusal as before
        logger.info("seat failover from %s for %s found no usable seat", seat, model, exc_info=True)
        return False
    if not runtime or not _install(agent, runtime):
        return False
    target = runtime['requested_provider']
    note = seat_capability.switch_note(target, model)
    logger.info("seat failover: %s refused %s; continuing on %s", seat, model, target)
    from agent.fallback_notice import announce_fallback_switch
    announce_fallback_switch(agent, note)
    agent._seat_switch_note = note
    return True


def _install(agent: Any, runtime: dict) -> bool:
    """Move the live agent's login selector to ``runtime``'s seat, and its primary snapshot with it so
    a transport rebuild or turn-start restore keeps the new seat."""
    entry = SimpleNamespace(id=None, access_token=runtime["api_key"], runtime_api_key=runtime["api_key"],
                            base_url=runtime.get("base_url"), runtime_base_url=runtime.get("base_url"))
    try:
        if not agent._swap_credential(entry):
            return False
    except Exception:  # health: allow BLE001 -- a failed swap leaves the refusal to the normal path
        logger.warning("seat failover could not install %s", runtime.get("requested_provider"), exc_info=True)
        return False
    agent.requested_provider = runtime["requested_provider"]
    primary = getattr(agent, "_primary_runtime", None)
    if isinstance(primary, dict):
        primary["api_key"] = runtime["api_key"]
        primary["requested_provider"] = runtime["requested_provider"]
        if isinstance(primary.get("client_kwargs"), dict):
            primary["client_kwargs"] = {**primary["client_kwargs"], "api_key": runtime["api_key"]}
    return True
