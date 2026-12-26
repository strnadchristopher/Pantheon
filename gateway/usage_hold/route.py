"""Which subscription a chat runs on, whether a failed turn spent it, and what else could take over.

Every function here reads files or the store: call it off the owner loop.
"""
from __future__ import annotations

import re
from contextlib import contextmanager
from pathlib import Path

from hermes_cli import fork_subscriptions as subscriptions

#: The OpenAI model the card offers when the live verified catalog lists it.
#: ``fork_subscriptions.usage_hold_openai_model`` in config.yaml overrides it.
PREFERRED_OPENAI_MODEL = 'gpt-6.3-astra'
#: Provider limits that count only with a named reset time, or a reading that shows the window spent.
_LIMIT_CODES = frozenset({'rate_limit', 'billing', 'billing_unverified', 'free_plan_limit'})
_WINDOWS = ('five_hour', 'weekly')


@contextmanager
def owner_scope(authority):
    """Bind the owning profile's home, config and secrets."""
    from gateway.run import _profile_runtime_scope
    with _profile_runtime_scope(Path(authority.profile_id)):
        yield


def model_label(model: str) -> str:
    """``claude-opus-5-6[1m]`` -> ``Opus 5.6``; ``gpt-6.3-astra`` -> ``6.3 Astra``; else the id."""
    from hermes_cli.seat_capability import base_model
    name = base_model(model)
    if found := re.fullmatch(r'claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?', name):
        family, major, minor = found.groups()
        return f'{family.title()} {major}' + (f'.{minor}' if minor else '')
    if found := re.fullmatch(r'gpt-(\d+(?:\.\d+)?)(?:-([a-z-]+))?', name):
        version, suffix = found.groups()
        return f'{version} {suffix.replace("-", " ").title()}' if suffix else f'GPT-{version}'
    return name


def route_label(route: str) -> str:
    return subscriptions.LABELS[subscriptions.CODEX if route == subscriptions.OPENAI_ROUTE else route]


def profile_config():
    from hermes_cli.config import load_config
    return load_config()


def session_route(authority, session_id: str, surface: dict) -> tuple[str, str] | None:
    """``(route, model)`` of the subscription the failed turn ran on, or None when it cannot be verified.

    Read from the session's pinned policy, then moved exactly as the turn's own route resolution moves
    it (``seat_capability.seat_for``), and checked against the transport and model the failure names.
    The surface's provider is that transport, never the seat.
    """
    from gateway.session_persistence import authority_persistence
    from gateway.session_policy import profile_read_scope, restore_policy
    from hermes_cli.seat_capability import base_model, seat_for
    receipt = authority_persistence(authority).bindings.receipt(session_id)
    if receipt is None or not receipt.policy:
        return None
    policy = restore_policy(receipt.policy)
    with profile_read_scope(policy, authority):
        pinned = policy.config(authority).get('model') or {}
        current = str(policy.current_model(authority) or '')
    model = str(surface.get('model') or current)
    # Account bindings are the owning profile's, not part of the session's pinned policy.
    config = profile_config()
    route = pinned.get('provider')
    bound = subscriptions.bindings(config)
    if not bound.enabled or not model:
        return None
    if base_model(model) != base_model(str(pinned.get('default') or current or model)):
        return None  # a fallback or a newer pick ran this turn, not the pinned route
    transport = str(surface.get('provider') or '')
    if route == subscriptions.OPENAI_ROUTE:
        return (route, model) if bound.openai_sha256 and transport in ('', 'openai-codex', route) else None
    if route not in subscriptions.CLAUDE_SEATS or transport not in ('', subscriptions.DIRECTSDK, route):
        return None
    seat = seat_for(config, model, route)
    route = seat.seat if seat else route
    return (route, model) if bound.claude[subscriptions.CLAUDE_SEATS.index(route)] else None


def reading(config: dict, route: str) -> dict:
    """The cached usage row for ``route`` (never waits on a provider)."""
    account = subscriptions.CODEX if route == subscriptions.OPENAI_ROUTE else route
    rows = subscriptions.summary(config).get('accounts') or ()
    return next((row for row in rows if row.get('id') == account), {})


def spent_reset(row: dict) -> tuple[bool, float | None]:
    """``(a window is spent, when the last spent window comes back)``."""
    spent = [row[name] for name in _WINDOWS if subscriptions._spent(row, name)]
    resets = [window['resets_at'] for window in spent if isinstance(window.get('resets_at'), (int, float))]
    return bool(spent), max(resets) if resets else None


def has_usage_again(row: dict, since: float) -> bool:
    """A reading observed after ``since`` that shows usage left in every known window."""
    observed = row.get('observed_at')
    known = [row[name]['remaining_pct'] for name in _WINDOWS
             if (row.get(name) or {}).get('status') == 'known']
    return isinstance(observed, (int, float)) and observed > since and bool(known) and min(known) > 0


def usage_stop(surface: dict, row: dict, now: float) -> tuple[bool, float | None]:
    """``(the failure is a real subscription usage limit, its reset time)``.

    Decided by code, never by ``kind``: ``subscription_exhausted`` also covers plans that never include
    the model, and real stops arrive as ``rate_limited``."""
    code = surface.get('code')
    named = surface.get('resets_at')
    named = float(named) if isinstance(named, (int, float)) and named > now else None
    spent, window_reset = spent_reset(row)
    window_reset = window_reset if window_reset and window_reset > now else None
    if code == 'usage_window' or (code in _LIMIT_CODES and (named or spent)):
        return True, named or window_reset
    return False, None


def openai_model(config: dict, verified: list[str]) -> str | None:
    """The preferred OpenAI model when the live verified catalog lists it, else None."""
    from hermes_cli.seat_capability import base_model
    wanted = (config.get('fork_subscriptions') or {}).get('usage_hold_openai_model') or PREFERRED_OPENAI_MODEL
    if wanted in verified:
        return wanted
    return next((model for model in verified if base_model(model) == base_model(wanted)), None)


def switch_options(config: dict, route: str, model: str) -> list[dict]:
    """The other subscriptions that can take the work now, as wire options.

    Without the preferred model in the verified catalog, OpenAI offers ``usable_routes``' own pick and
    ``model_label`` names it, so the card never claims a model it will not run."""
    from gateway.session_subscriptions import usable_routes
    snapshot = subscriptions._cached_catalog(subscriptions.bindings(config), refresh=False, non_blocking=True)
    verified = (getattr(snapshot, 'verified_models', None) or {}).get(subscriptions.OPENAI_ROUTE) or []
    order = subscriptions.ROUTES.index
    options = []
    for item in sorted(usable_routes(config, exclude={route}, model=model), key=lambda item: order(item['route'])):
        pick = item['model']
        if item['route'] == subscriptions.OPENAI_ROUTE:
            pick = openai_model(config, verified) or pick
        remaining = item['remaining_pct']
        options.append({'id': f"switch:{item['route']}", 'kind': 'switch', 'label': route_label(item['route']),
                        'route': item['route'], 'model': pick, 'model_label': model_label(pick),
                        'remaining_pct': None if remaining is None else float(round(remaining))})
    return options
