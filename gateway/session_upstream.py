"""Owner-only upstream review through the canonical session gateway."""

import asyncio
import subprocess
from functools import partial
from pathlib import Path

from pydantic import ValidationError

from gateway.session_config import _authorize
from hermes_cli.upstream.intake import Intake
from hermes_cli.upstream.ledger import State
from persistence.authority.bindings import local_session_id
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.upstream import UpstreamAction


UPDATES_REQUEST_ID = "pantheon-updates-v1"


def handlers(connection):
    return {
        "upstream.status": partial(status, connection),
        "upstream.decide": partial(decide, connection),
        "upstream.open": partial(open_chat, connection),
    }


def _intake(connection, ref, params):
    _authorize(connection, ref, params)
    if "session:operator" not in connection.actor.capabilities:
        raise AuthorityRefusal("permission_denied")
    return Intake(home=Path(connection.authority.profile_id))


async def status(connection, ref, params):
    intake = _intake(connection, ref, params)
    try:
        briefing = await asyncio.to_thread(intake.status)
        return {**briefing, "session_id": local_session_id(
            connection.authority.profile_id, connection.actor.subject, UPDATES_REQUEST_ID,
        )}
    except (ValueError, OSError) as exc:
        raise AuthorityRefusal("upstream_unavailable", detail=str(exc)) from exc


async def decide(connection, ref, params):
    intake = _intake(connection, ref, params)
    try:
        request = UpstreamAction.model_validate(params)
    except ValidationError as exc:
        raise AuthorityRefusal("invalid_params", detail=str(exc)) from exc
    try:
        state = State.TAKEN if request.action == "take" else State.SKIPPED
        return await asyncio.to_thread(intake.decide, request.group, state, request.reason)
    except (ValueError, OSError, TimeoutError, subprocess.TimeoutExpired) as exc:
        raise AuthorityRefusal("upstream_action_failed", detail=str(exc)) from exc


async def open_chat(connection, ref, params):
    intake = _intake(connection, ref, params)
    try:
        repo = await asyncio.to_thread(intake.checkout)
    except (ValueError, OSError) as exc:
        raise AuthorityRefusal("upstream_unavailable", detail=str(exc)) from exc
    snapshot = await connection._create({
        "request_id": UPDATES_REQUEST_ID,
        "source": "updates",
        "toolsets": ["upstream"],
        "cwd": str(repo),
        "hidden": True,
        "follow_profile_config": True,
    }, None)
    return {"session_id": snapshot["stored_session_id"]}
