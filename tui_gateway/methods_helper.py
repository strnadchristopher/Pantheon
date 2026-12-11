"""Desktop helper-model setting (``auxiliary.helper``): one small model for Auto routing, project
detection and prompt enhancement. Rebound onto server.py's globals at install."""

from .method_ctx import HandlerRegistry, bind_module

_registry = HandlerRegistry()
method = _registry.method
_profile_scoped = _registry.profile_scoped


def _helper_payload(cfg: dict) -> dict:
    from agent import helper_model
    from hermes_cli import fork_subscriptions
    quota = None
    try:
        quota = fork_subscriptions.summary(cfg)
    except Exception:  # health: allow BLE001 -- the options still list without quota ordering
        quota = None
    return helper_model.options(cfg, quota)


@method("helper.options")
@_profile_scoped
def _(rid, params):
    return _ok(rid, _helper_payload(_load_cfg()))  # ty: ignore[unresolved-reference]  # rebound onto server.py globals


@method("helper.set")
@_profile_scoped
def _(rid, params):
    provider, model = params.get("provider"), params.get("model")
    if not isinstance(provider, str) or not provider.strip() or not isinstance(model, str):
        return _err(rid, 4002, "provider and model are required")  # ty: ignore[unresolved-reference]  # rebound onto server.py globals
    from agent.helper_model import AUTO
    from hermes_cli import fork_subscriptions
    provider = provider.strip()
    if provider != AUTO and (provider not in (*fork_subscriptions.CLAUDE_SEATS, fork_subscriptions.OPENAI_ROUTE)
                             or not model.strip()):
        return _err(rid, 4002, "the helper runs on a Claude seat or the OpenAI subscription route")  # ty: ignore[unresolved-reference]  # rebound onto server.py globals
    _write_config_keys({"auxiliary.helper.provider": provider,  # ty: ignore[unresolved-reference]  # rebound onto server.py globals
                        "auxiliary.helper.model": "" if provider == AUTO else model.strip()})
    return _ok(rid, _helper_payload(_load_cfg()))  # ty: ignore[unresolved-reference]  # rebound onto server.py globals


def register(server) -> None:
    bind_module(globals(), server, skip=("_",))
