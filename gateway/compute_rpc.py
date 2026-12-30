"""The fleet view's RPCs over the compute scheduler (``plugins/compute-scheduler``)."""
import asyncio
from functools import partial
from importlib import import_module

from pydantic import ValidationError

from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authorities import async_owner_scope, require_serving
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.compute import ComputeControlParams, ComputeFleetParams


def handlers(connection):
    return {'compute.fleet': partial(_handle, connection, ComputeFleetParams),
            'compute.control': partial(_handle, connection, ComputeControlParams)}


async def _handle(connection, model, ref, params):
    actor, authority = connection.actor, connection.authority
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if not _PURPOSE_CAPABILITIES['interactive'] <= actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    try:
        request = model.model_validate(params, strict=True)
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    fleet = import_module('plugins.compute-scheduler.fleet')
    async with async_owner_scope(authority):
        if not isinstance(request, ComputeControlParams):
            return await asyncio.to_thread(fleet.snapshot)
        try:
            return await asyncio.to_thread(fleet.control, request.host, request.do, 'the user')
        except ValueError as exc:
            raise AuthorityRefusal('not_found', field='host') from exc
