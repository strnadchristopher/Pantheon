"""Subscription policy for the fork Desktop's authenticated canonical sessions."""
import asyncio
import json
from dataclasses import replace
from pathlib import Path

from gateway.session_policy import pin_reasoning_effort
from hermes_cli import fork_subscriptions as subscriptions
from persistence.core.errors import AuthorityRefusal


def is_pinned(config):
    return (config.get("model") or {}).get("provider") in subscriptions.ROUTES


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


def stage_desktop_route(policy, config, params):
    """Pin Auto once, on creation, while keeping the client's idempotency request intact."""
    bound = subscriptions.bindings(config)
    if not bound.enabled or params.get("source") not in ("desktop", "gui"):
        return policy
    provider = params.get("provider")
    if provider in subscriptions.ROUTES and params.get("model"):
        model = params["model"]
        effort = params.get("reasoning")
    elif wants_auto(params):
        provider, model, effort = subscriptions.auto_pick(subscriptions.summary(config))
    else:
        raise AuthorityRefusal("model_resolution_failed", detail="Choose a fork subscription or Local Inference")
    if any(key in params for key in ("api_key", "base_url")):
        raise AuthorityRefusal("invalid_params", detail="Subscription routes use the owner's account binding")
    frozen = policy.config()
    frozen["model"] = {"provider": provider, "default": model, "fork_subscription_pinned": True}
    frozen["fork_subscriptions"] = config["fork_subscriptions"]
    frozen.setdefault("agent", {})["service_tier"] = "normal"
    if effort:
        pin_reasoning_effort(frozen, effort, session=True)
    return replace(policy, model=model, config_json=json.dumps(frozen))


def task_model_params(authority, model):
    """Resolve an optional thread model against the owner's configured subscription inventory."""
    from gateway.session_policy import profile_config
    config = profile_config(authority)
    bound = subscriptions.bindings(config)
    if not bound.enabled:
        return {'model': model}
    provider, _, name = model.partition(':')
    if provider not in subscriptions.ROUTES:
        catalog = subscriptions._cached_catalog(bound, refresh=False, non_blocking=True)
        routes = [route for route, models in catalog.verified_models.items()
                  if route in subscriptions.ROUTES and model in models] if catalog else []
        if not routes:
            raise AuthorityRefusal('model_resolution_failed',
                                   detail='Choose a verified subscription model or use the default route.')
        configured = config.get('model')
        default = configured.get('provider') if isinstance(configured, dict) else None
        provider, name = (default if default in routes else routes[0]), model
    return {'provider': provider, 'model': name}


def switch_result(model, provider, config, current_provider):
    from hermes_cli.model_switch import ModelSwitchResult
    if not subscriptions.bindings(config).enabled or provider not in subscriptions.ROUTES:
        return ModelSwitchResult(success=False)
    try:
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
