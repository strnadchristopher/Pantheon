"""The canonical desktop cleanup controls run under the owning profile."""

import asyncio
from functools import partial

from gateway.session_config import _authorize
from gateway.session_tui_config import _authorize_write, _write_profile_config
from persistence.core.errors import AuthorityRefusal


def handlers(connection):
    return {
        "cleanup.status": partial(read_cleanup, connection),
        "cleanup.configure": partial(configure_cleanup, connection),
        "cleanup.run": partial(run_cleanup, connection),
    }


def cleanup_changes(params, current):
    from dataclasses import asdict

    from agent.janitor.service import Settings
    from tui_gateway.contracts.cleanup import CleanupUpdateParams

    patch = CleanupUpdateParams.model_validate(params).model_dump(exclude_none=True, exclude={"profile"})
    Settings.validate(asdict(current) | patch)
    return patch


def _check_params(params, *, configure=False):
    from tui_gateway.contracts.cleanup import CleanupUpdateParams, ProfileParams

    (CleanupUpdateParams if configure else ProfileParams).model_validate(params)


async def read_cleanup(connection, ref, params):
    from agent.janitor.service import status

    _authorize(connection, ref, params)
    try:
        _check_params(params)
        return await asyncio.to_thread(status)
    except ValueError as exc:
        raise AuthorityRefusal("invalid_params", detail=str(exc)) from exc


async def configure_cleanup(connection, ref, params):
    from agent.janitor.service import settings, status

    _authorize_write(connection, ref, params)

    def edit(config):
        patch = cleanup_changes(params, settings())
        section = config.get("cleanup")
        config["cleanup"] = (section if isinstance(section, dict) else {}) | patch
        return None, tuple(f"cleanup.{key}" for key in patch)

    try:
        await asyncio.to_thread(_write_profile_config, connection, edit)
    except ValueError as exc:
        raise AuthorityRefusal("invalid_params", detail=str(exc)) from exc
    return await asyncio.to_thread(status)


async def run_cleanup(connection, ref, params):
    from agent.janitor.service import run, status

    _authorize_write(connection, ref, params)

    def apply():
        run(apply=True, source="desktop")
        return status()

    try:
        _check_params(params)
        return await asyncio.to_thread(apply)
    except ValueError as exc:
        raise AuthorityRefusal("invalid_params", detail=str(exc)) from exc
