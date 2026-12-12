"""Read-only webhook inventory and projection of verified agent settlements."""

import re
from pathlib import Path

from agent.runtime_scope import bind_state, scope_for_profile
from cron import routine_outcomes as outcomes, routine_store as store


def routine_id(route: str) -> str:
    return "webhook:" + route


def inventory(home: Path, profile: str) -> list[dict]:
    routes = _configured_routes(home, profiles=(profile, "default"))
    # The default listener can bind a route explicitly to a named profile.
    # Only those bindings belong in that profile's inventory.
    if profile != "default" and home.parent.name == "profiles":
        shared = _configured_routes(home.parent.parent, profiles=(profile,))
        routes = {**shared, **routes}
    return list(routes.values())


def _configured_routes(home: Path, *, profiles: tuple[str, ...]) -> dict[str, dict]:
    from gateway.config_loader import platform_blocks
    from hermes_cli.webhook import _load_subscriptions

    # Inventory only needs the configured shape. Do not borrow environment
    # substitutions or read credentials from another dashboard profile.
    with bind_state(scope_for_profile(home), secrets={}, terminal=False):
        block = platform_blocks(home, also=frozenset({"webhook"})).get("webhook", {})
        routes = _load_subscriptions()
    static = (block.get("extra") or {}).get("routes", {})
    if isinstance(static, dict):
        routes.update(static)
    return {
        name: {
            "id": routine_id(name),
            "name": name,
            "schedule_display": "On webhook event",
            "enabled": enabled,
            "state": "scheduled" if enabled else "paused",
        }
        for name, route in routes.items()
        if isinstance(name, str)
        and re.fullmatch(r"[A-Za-z0-9_.-]{1,160}", name)
        and isinstance(route, dict)
        and route.get("profile", "default") in profiles
        for enabled in (
            block.get("enabled") is not False and route.get("enabled") is not False,
        )
    }


def record_settlement(handle, receipt) -> None:
    from gateway.platforms.webhook import _WebhookDeliveryIdentity

    saved = handle.admissions.settled_result(admission_id=receipt.admission_id)
    if saved is None or not saved.result:
        return
    row = saved.record
    envelope = row.payload.get("native_text_v1") or {}
    source = envelope.get("source") or {}
    if (
        row.target_session_id != receipt.ref.session_id
        or row.generation != receipt.execution_generation
        or row.status != "terminal"
        or row.outcome not in ("completed", "failed")
        or source.get("platform") != "webhook"
        or envelope.get("automation") is not None
    ):
        return
    route = _WebhookDeliveryIdentity.route_from_chat_id(source["chat_id"])
    result = saved.result.get("result") or {}
    success = row.outcome == "completed"
    text = result.get("final_response") if success else result.get("error")
    # The profile's persistence handle owns both the exact result and its real session ID.
    home = handle.scope.profile_dir
    with bind_state(scope_for_profile(home), secrets={}, terminal=False):
        store.record(
            home,
            routine_id(route),
            row.admission_id,
            outcomes.classify(success, text),
            session_id=row.target_session_id,
        )
