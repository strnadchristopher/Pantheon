"""Cleanup on the legacy desktop profile transport."""

from .method_ctx import HandlerRegistry, bind_module

_registry = HandlerRegistry()
method = _registry.method
_profile_scoped = _registry.profile_scoped


@method("cleanup.status")
@_profile_scoped
def _(rid, params):
    from agent.janitor.service import status

    return _ok(rid, status())


@method("cleanup.configure")
@_profile_scoped
def _(rid, params):
    from agent.janitor.service import settings, status
    from gateway.session_cleanup import cleanup_changes
    from hermes_cli.config_backend import CONFIG_MUTATION_LOCK, ConfigWriteError

    try:
        with CONFIG_MUTATION_LOCK:
            patch = cleanup_changes(params, settings())
            _write_config_keys({f"cleanup.{key}": value for key, value in patch.items()})
    except (ValueError, ConfigWriteError) as exc:
        return _err(rid, 4002, str(exc))
    return _ok(rid, status())


@method("cleanup.run")
@_profile_scoped
def _(rid, params):
    from agent.janitor.service import run, status

    run(apply=True, source="desktop")
    return _ok(rid, status())


def register(server):
    bind_module(globals(), server, skip=("_",))
