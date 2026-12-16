"""Canonical project decision-ledger RPCs over the profile's ``projects.db``."""
import asyncio
from functools import partial
from typing import cast

from pydantic import ValidationError

from gateway import project_board_sessions as sessions
from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authorities import require_serving
from hermes_cli import project_decisions as ledger
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.project_decisions import DecisionActParams, DecisionSaveParams, DecisionsListParams
from tui_gateway.contracts.registry import CANONICAL_METHODS


def handlers(connection):
    return {f'projects.decisions.{name}': partial(_handle, connection, name) for name in ('list', 'save', 'act')}


def _read(authority, operation, *args):
    with sessions.database(authority) as db:
        return operation(db, *args)


async def _handle(connection, name, ref, params):
    actor, authority = connection.actor, connection.authority
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if not _PURPOSE_CAPABILITIES['interactive'] <= actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    model = cast(type[DecisionsListParams | DecisionSaveParams | DecisionActParams],
                 CANONICAL_METHODS[f'projects.decisions.{name}'].params)
    try:
        request = model.model_validate(params, strict=True)
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    if not request.project_id.strip():
        raise AuthorityRefusal('invalid_params', field='project_id')
    read = partial(_read, authority)
    if isinstance(request, DecisionsListParams):
        return {'decisions': await asyncio.to_thread(read, ledger.listing, actor, request.project_id,
                                                     request.include_dismissed)}
    if isinstance(request, DecisionSaveParams):
        revision = request.revision if 'revision' in request.model_fields_set else None
        return {'decision': await asyncio.to_thread(read, ledger.save, actor, request.project_id, request.id,
                                                    revision, request.decision, request.rationale)}
    return {'decision': await asyncio.to_thread(read, ledger.act, actor, request.project_id, request.id,
                                                request.revision, request.action)}
