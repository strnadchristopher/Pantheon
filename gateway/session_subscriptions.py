"""Subscription policy for the fork Desktop's authenticated canonical sessions."""
import asyncio
import json
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import replace
from pathlib import Path
from typing import Literal

from agent import auto_route
from gateway.session_policy import pin_reasoning_effort
from hermes_cli import fork_subscriptions as subscriptions
from persistence.core.errors import AuthorityRefusal


ThreadRoutingClass = Literal['routine', 'hard', 'design']
THREAD_ROUTING_CLASS_DESCRIPTION = (
    'Use routine for small, well-specified checks or mechanical changes; hard for ambiguous or complex work; '
    'design for UI or visual design. Omit to infer from the brief.'
)
MODEL_DESCRIPTION = ('Only when the user named a model for this work: its name as they said it, such as "Opus 5.6", or '
                     'provider:model. Omit otherwise.')
ThreadEffort = Literal['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']
EFFORT_DESCRIPTION = 'Only when the user named a reasoning effort for this work. Omit otherwise.'
_DECLARED_TIERS = {'routine': 'quick', 'hard': 'hard', 'design': 'design'}
_THREAD_CREATION: ContextVar[tuple[str, ThreadRoutingClass | None, str | None] | None] = ContextVar(
    'agent_thread_creation', default=None)
THREAD_ROUTE = '_agent_thread_route'


@contextmanager
def agent_thread_creation(brief: str, routing_class: ThreadRoutingClass | None = None, effort: str | None = None):
    """Owner-local marker, never accepted from a client or written to a creation receipt."""
    token = _THREAD_CREATION.set((brief, routing_class, effort))
    try:
        yield
    finally:
        _THREAD_CREATION.reset(token)


def thread_route(config, brief, explicit=None, *, routing_class: ThreadRoutingClass | None = None, effort=None):
    """Where an agent's new thread runs. A named *effort* wins over the one its model or tier would get."""
    choice = _thread_route(config, brief, explicit, routing_class)
    return replace(choice, effort=effort, reason=f'{choice.reason}; {effort} effort as asked') if effort else choice


def _thread_route(config, brief, explicit, routing_class):
    if explicit:
        tier, reason = None, 'Manager picked the model'
    elif routing_class is not None:
        tier, reason = _DECLARED_TIERS[routing_class], f'Declared {routing_class} work'
    else:
        tier, reason = auto_route.assess_thread(brief)
        reason = f'Inferred: {reason}'
    claude, claude_effort = auto_route.TIERS[tier or 'hard']['claude']
    provider, model = subscriptions.thread_subscription(config, claude_model=claude,
                                                        openai_model=subscriptions.SOL, explicit=explicit)
    if explicit:
        return auto_route.RouteChoice(provider, model, '', None, reason)
    if provider == subscriptions.OPENAI_ROUTE:
        reason += '; OpenAI subscription fallback: no eligible Claude login'
        effort = 'low' if tier == 'quick' else 'high'
    else:
        reason += '; Claude login with quota room'
        effort = claude_effort
    return auto_route.RouteChoice(provider, model, effort, tier, reason)


def active_thread_config():
    """The turn's owner-stamped launch policy, in gateway and managed workers alike."""
    from gateway.session_policy import active_policy
    policy = active_policy()
    config = policy.config(secrets=False) if policy is not None else {}
    return config if THREAD_ROUTE in config else None


def thread_login_fixed(config, provider, model):
    route = config[THREAD_ROUTE]
    return bool(route.get('fixed_login') or route.get('model') != model or route.get('provider') != provider)


def is_pinned(config):
    return THREAD_ROUTE in config or (config.get("model") or {}).get("provider") in subscriptions.ROUTES


def wants_auto(params):
    provider = params.get("provider")
    return provider == subscriptions.AUTO or (not provider and not params.get("model"))


def warm_desktop_route(params):
    from gateway.session_local import load_profile_config, profile_env_scope
    from gateway.session_policy import BYPASS_FIELDS
    if (params.get("source") in ("desktop", "gui") and wants_auto(params)
            and not any(params.get(name) is True for name in BYPASS_FIELDS)):
        with profile_env_scope():
            subscriptions.summary(load_profile_config(), wait=True)


def warm_thread_route():
    """Refresh stale or absent quota before selection; only call off the owner loop."""
    from gateway.session_local import load_profile_config, profile_env_scope
    with profile_env_scope():
        subscriptions.summary(load_profile_config(), wait=True, thread_policy=True)


def stage_desktop_route(policy, config, params):
    """Pin Auto once, on creation, while keeping the client's idempotency request intact."""
    thread = _THREAD_CREATION.get()
    bound = subscriptions.bindings(config)
    if not bound.enabled or params.get("source") not in ("desktop", "gui"):
        if thread is not None:
            raise AuthorityRefusal('model_resolution_failed', detail='Agent-started threads need a verified subscription binding.')
        return policy
    provider = params.get("provider")
    choice = (thread_route(config, thread[0], params.get('model'), routing_class=thread[1], effort=thread[2])
              if thread is not None else None)
    if choice is not None:
        provider, model, effort = choice.provider, choice.model, choice.effort
    elif provider in subscriptions.ROUTES and params.get("model"):
        model = params["model"]
        effort = params.get("reasoning")
        provider = capable_seat(config, provider, model)
    elif wants_auto(params):
        provider, model, effort = subscriptions.auto_pick(subscriptions.summary(config))
    else:
        raise AuthorityRefusal("model_resolution_failed", detail="Choose a fork subscription or Local Inference")
    if any(key in params for key in ("api_key", "base_url")):
        raise AuthorityRefusal("invalid_params", detail="Subscription routes use the owner's account binding")
    frozen = policy.config()
    frozen["model"] = {"provider": provider, "default": model, "fork_subscription_pinned": True}
    if choice is not None:
        frozen[THREAD_ROUTE] = {"provider": provider, "model": model, "effort": effort,
                                "tier": choice.tier, "reason": choice.reason,
                                "fixed_login": bool((params.get('model') or '').rpartition(':')[0])}
    frozen["fork_subscriptions"] = config["fork_subscriptions"]
    frozen.setdefault("agent", {})["service_tier"] = "normal"
    if effort:
        pin_reasoning_effort(frozen, effort, session=True)
    return replace(policy, model=model, config_json=json.dumps(frozen))


def capable_seat(config, provider, model):
    """``provider`` unless it is a Claude seat that cannot run ``model``: then the seat that can.
    Refuses in one sentence when no seat can (``seat_capability.no_seat_note``)."""
    from hermes_cli import seat_capability
    if provider not in subscriptions.CLAUDE_SEATS:
        return provider
    choice = seat_capability.seat_for(config, model, provider)
    if choice is None:
        raise AuthorityRefusal("model_resolution_failed", detail=seat_capability.no_seat_note(model))
    return choice.seat


def task_model_params(authority, model, *, delegated=False):
    """Resolve an optional thread model against the owner's configured subscription inventory."""
    if delegated:
        # Preserve the manager's request identity. Only canonical creation chooses the actual login.
        return {'provider': subscriptions.AUTO, 'model': model}
    from gateway.session_policy import profile_config
    config = profile_config(authority)
    bound = subscriptions.bindings(config)
    if not bound.enabled:
        return {'model': model}
    provider, _, name = model.partition(':')
    if provider not in subscriptions.ROUTES:
        catalog = subscriptions._cached_catalog(bound, refresh=False, non_blocking=True)
        from hermes_cli.seat_capability import can_run
        routes = [route for route, models in catalog.verified_models.items()
                  if route in subscriptions.ROUTES and model in models and can_run(route, model)] if catalog else []
        if not routes:
            raise AuthorityRefusal('model_resolution_failed',
                                   detail='Choose a verified subscription model or use the default route.')
        configured = config.get('model')
        default = configured.get('provider') if isinstance(configured, dict) else None
        provider, name = (default if default in routes else routes[0]), model
    else:
        provider = capable_seat(config, provider, name)
    return {'provider': provider, 'model': name}


def switch_result(model, provider, config, current_provider):
    from hermes_cli.model_switch import ModelSwitchResult
    if not subscriptions.bindings(config).enabled or provider not in subscriptions.ROUTES:
        return ModelSwitchResult(success=False)
    try:
        # A seat that cannot run the model is never chosen: the pick moves to one that can, now,
        # rather than failing the next turn (the receipt carries the seat actually committed).
        provider = capable_seat(config, provider, model)
        runtime = subscriptions.pinned_runtime(provider, config, model)
    except (RuntimeError, ValueError):
        return ModelSwitchResult(success=False)
    return ModelSwitchResult(success=True, new_model=model, target_provider=provider,
                             provider_changed=provider != current_provider, api_mode=runtime["api_mode"])


async def quota(connection, ref, params):
    from gateway.session_config import _authorize
    _authorize(connection, ref, params)

    def read():
        from gateway.run import _profile_runtime_scope
        from hermes_cli.config import load_config
        with _profile_runtime_scope(Path(connection.authority.profile_id)):
            return subscriptions.summary(load_config(), wait=True)

    return await asyncio.to_thread(read)


async def runtime_update(connection, ref, params):
    from gateway.session_config import _authorize
    _authorize(connection, ref, params)

    def read():
        from gateway.run import _profile_runtime_scope
        from hermes_cli.config import load_config
        from hermes_cli.fork_runtime_release import inference_status
        with _profile_runtime_scope(Path(connection.authority.profile_id)):
            if not subscriptions.bindings(load_config()).enabled:
                return {"enabled": False}
            return inference_status()

    return await asyncio.to_thread(read)


#: Failure kinds another login can fix (``agent/turn_failure_kind.py``).
SWITCHABLE_KINDS = frozenset({'subscription_exhausted', 'auth_expired', 'rate_limited', 'model_unavailable'})


def route_of_account(account_id):
    return subscriptions.OPENAI_ROUTE if account_id == subscriptions.CODEX else account_id


def usable_routes(config, *, exclude=(), model=None):
    """Subscriptions that could take a turn now: ``[{route, label, model, remaining_pct}]``, most headroom first.

    Reads only cached quota and catalog (never waits on a provider): a login whose fresh reading says a
    window is spent is left out; an unread one is kept (it may well work) after the measured ones.
    With the chat's ``model``, a Claude seat keeps that model and is listed only when it can run it
    (a quota switch never lands Fable on a seat that refuses it, nor silently trades it for Opus)."""
    from hermes_cli.seat_capability import base_model, can_run
    bound = subscriptions.bindings(config)
    if not bound.enabled:
        return []
    data = subscriptions.summary(config)
    snapshot = subscriptions._cached_catalog(bound, refresh=False, non_blocking=True)
    models = getattr(snapshot, 'verified_models', None) or {}
    out = []
    for row in data.get('accounts') or ():
        route = route_of_account(row.get('id'))
        if route not in subscriptions.ROUTES or route in exclude or not models.get(route):
            continue
        if subscriptions._spent(row, 'five_hour') or subscriptions._spent(row, 'weekly'):
            continue
        known = [window['remaining_pct'] for window in (row.get('five_hour') or {}, row.get('weekly') or {})
                 if window.get('status') == 'known' and isinstance(window.get('remaining_pct'), (int, float))]
        preferred = subscriptions.SOL if route == subscriptions.OPENAI_ROUTE else subscriptions.OPUS
        pick = preferred if preferred in models[route] else models[route][0]
        if route in subscriptions.CLAUDE_SEATS and model and base_model(model).startswith('claude-'):
            same = [m for m in models[route] if base_model(m) == base_model(model)]
            if not same or not can_run(route, model):
                continue
            pick = model if model in same else same[0]
        out.append({'route': route, 'label': row.get('label') or route, 'model': pick,
                    'remaining_pct': min(known) if known else None})
    out.sort(key=lambda item: (item['remaining_pct'] is None, -(item['remaining_pct'] or 0)))
    return out


def failure_alternatives(authority, surface, *, spent=None):
    """Other logins that could take a turn this failure stopped, for its card; [] when none or not relevant."""
    if not isinstance(surface, dict) or surface.get('kind') not in SWITCHABLE_KINDS:
        return []
    try:
        from gateway.run import _profile_runtime_scope
        from hermes_cli.config import load_config
        with _profile_runtime_scope(Path(authority.profile_id)):
            return usable_routes(load_config(), exclude={surface.get('provider'), spent}, model=surface.get('model'))
    except Exception:  # health: allow BLE001 -- the card still says what happened
        return []
