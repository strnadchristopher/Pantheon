"""Wire contracts (see ``base.py``). Importing this package fills the registry tables; every topic
module is listed here so the generator and the runtime see the same catalog."""

from . import (
    approval_settings,
    artifacts,
    billing_delegation_pets,
    common,
    changes,
    cleanup,
    compute,
    config_control,
    connectors,
    connectors_operation,
    daily_results,
    desktop_ui,
    display,
    events,
    groups_bot_relay,
    home_attention,
    i18n,
    liveness,
    machine,
    notifications,
    profiles_vault_complete_foreign_subagents,
    projects_pets,
    project_board,
    project_decisions,
    prompt_voice,
    server_requests,
    sessions,
    tools_commands,
    tools_mcp_plugins,
    upstream,
    usage_hold,
)
from . import canonical
from .base import JsonValue, Params, Payload, Result, WireEnum
from .registry import CANONICAL_METHODS, CANONICAL_NAMESPACES, EVENTS, METHODS, SERVER_REQUESTS

__all__ = ["CANONICAL_METHODS", "CANONICAL_NAMESPACES", "EVENTS", "METHODS", "SERVER_REQUESTS", "JsonValue", "Params", "Payload", "Result", "WireEnum"]
