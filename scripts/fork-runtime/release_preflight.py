"""Can this release serve a turn with TODAY's config? Run with a release's own interpreter.

    <release>/venv/bin/python -I scripts/fork-runtime/release_preflight.py

Prints one JSON line and exits 0 when every provider a turn can be routed to resolves, 1 when one
does not, 2 when the release cannot even load its config. Read-only: no network, no turn, no writes
beyond what importing the release's config module does. Deliberately version-tolerant (no imports
from this checkout): it runs against OLD releases to decide whether rolling back to them is safe.

A release that answers /health but cannot resolve the configured provider fails every turn with
``AuthError: Unknown provider '...'`` (the 2026-12-15 Noah rollback to 20261207.0131), so the
dead-man and switch must ask this question, not just whether the process is up.
"""
from __future__ import annotations

import json
import sys


def _accounts(cfg: dict) -> dict:
    subs = cfg.get("fork_subscriptions")
    if not isinstance(subs, dict) or not subs.get("enabled", True):
        return {}
    accounts = subs.get("accounts")
    return accounts if isinstance(accounts, dict) else {}


def _route_failures(cfg: dict) -> tuple[list[str], dict[str, str]]:
    """Fork-subscription routes a session can be frozen on: each bound seat must exist in this release.

    Sessions store the ROUTE (``claude-max``), not the transport, and resolve it through the release's
    ``fork_subscriptions`` table on every turn; a release without the seat falls through to the
    generic resolver and fails with ``Unknown provider``.
    """
    accounts = _accounts(cfg)
    if not accounts:
        return [], {}
    try:
        from hermes_cli import fork_subscriptions as fs
    except Exception as exc:  # health: allow BLE001 -- a release that cannot import its route table cannot serve
        return ["fork_subscriptions"], {"fork_subscriptions": f"{type(exc).__name__}: {exc}"[:200]}
    seats = tuple(getattr(fs, "CLAUDE_SEATS", ()))
    checked: list[str] = []
    failures: dict[str, str] = {}
    for name, value in accounts.items():
        name = str(name)
        if name == "openai":  # the Codex account is served by the OPENAI_ROUTE
            checked.append(name)
            if not getattr(fs, "OPENAI_ROUTE", None):
                failures[name] = "release has no fork OpenAI route"
        elif isinstance(value, dict) and value.get("directory"):  # a Claude subscription seat
            checked.append(name)
            if name not in seats:
                failures[name] = f"Unknown provider '{name}': release seats are {list(seats)}"
    return checked, failures


def main() -> int:
    try:
        from hermes_cli.config import load_config

        cfg = load_config()
    except Exception as exc:  # health: allow BLE001 -- any failure here means "cannot serve"
        print(json.dumps({"ok": False, "stage": "config", "error": f"{type(exc).__name__}: {exc}"[:300]}))
        return 2
    try:
        # Plugin providers (subscription seats, process:// transports) register on plugin load,
        # exactly as the gateway does before its first turn.
        from hermes_cli.plugins import discover_plugins

        discover_plugins()
    except Exception as exc:  # health: allow BLE001 -- the resolver below loads what it needs; record why
        print(f"plugin discovery failed: {type(exc).__name__}", file=sys.stderr)
    from hermes_cli.auth import resolve_provider

    checked, failures = _route_failures(cfg)
    model = cfg.get("model")
    provider = model.get("provider") if isinstance(model, dict) else None
    if isinstance(provider, str) and provider:
        checked.insert(0, provider)
        try:
            resolve_provider(provider)
        except Exception as exc:  # health: allow BLE001 -- any resolver failure is the verdict
            failures[provider] = f"{type(exc).__name__}: {str(exc).splitlines()[0]}"[:200]
    try:
        from hermes_cli.runtime_provider import resolve_runtime_provider

        resolve_runtime_provider()
    except Exception as exc:  # health: allow BLE001 -- any resolver failure is the verdict
        failures["<default model>"] = f"{type(exc).__name__}: {str(exc).splitlines()[0] if str(exc) else ''}"[:200]
    print(json.dumps({"ok": not failures, "checked": checked, "failures": failures}))
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
