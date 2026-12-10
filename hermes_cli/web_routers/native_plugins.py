"""Generic data-only native plugin door, shared by local and remote desktop clients."""
from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Literal

from fastapi import APIRouter, HTTPException, Request
from pydantic import BaseModel, ConfigDict, Field

from hermes_cli.native_plugin_protocol import LIMIT, execute, resolve

router = APIRouter()


class NativeView(BaseModel):
    model_config = ConfigDict(extra='forbid')
    surface: str = Field(max_length=64)
    resource: str = Field(default='', max_length=128)
    session: str | None = Field(default=None, max_length=256)
    data: object = None
    local: dict = Field(default_factory=dict)
    saved: dict = Field(default_factory=dict)


class NativeAction(BaseModel):
    model_config = ConfigDict(extra='forbid')
    name: str = Field(max_length=128)
    value: object = None


class NativeCall(BaseModel):
    model_config = ConfigDict(extra='forbid')
    version: Literal[1]
    operation: Literal['load', 'render', 'act', 'poll']
    view: NativeView
    action: NativeAction | None = None


async def invoke(plugin_id: str, payload: NativeCall, profile: str | None) -> dict:
    from hermes_cli.web_server_profiles import _config_profile_scope
    from hermes_constants import get_hermes_home
    with _config_profile_scope(profile):
        directory, spec = await asyncio.to_thread(resolve, plugin_id)
        home = Path(get_hermes_home())
        view = payload.view.model_dump()
        if (not isinstance(view.get('surface'), str)
                or not any(c['id'] == view['surface'] for c in spec['contributions'])
                or not isinstance(view.get('local'), dict) or not isinstance(view.get('saved'), dict)):
            raise ValueError('invalid_plugin_view')
        # No plugin can choose another plugin/profile for an RPC. Auth and the
        # native ticket scope guard run before this route; only scoped View is passed.
        result = await asyncio.to_thread(execute, directory, spec, home, payload.model_dump())
        # A disable during an in-flight call also refuses its result.
        await asyncio.to_thread(resolve, plugin_id)
        return result


@router.post('/api/native-plugins/{plugin_id}/call', include_in_schema=False)
async def call_native_plugin(plugin_id: str, request: Request, profile: str | None = None):
    try:
        body = bytearray()
        async for chunk in request.stream():
            body.extend(chunk)
            if len(body) > LIMIT:
                raise HTTPException(413, 'plugin_request_too_large')
        payload = NativeCall.model_validate_json(bytes(body))
        return await invoke(plugin_id, payload, profile)
    except PermissionError as exc:
        raise HTTPException(403, 'plugin_disabled') from exc
    except LookupError as exc:
        raise HTTPException(404, 'plugin_unavailable') from exc
    except TimeoutError as exc:
        raise HTTPException(504, 'plugin_timeout') from exc
    except (ValueError, TypeError) as exc:
        raise HTTPException(400, 'invalid_plugin_request') from exc
    except RuntimeError as exc:
        raise HTTPException(502, 'plugin_failed') from exc
