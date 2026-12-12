"""Scope, expiry and status for existing Nous sessions."""
import logging
from typing import Any, Optional

logger = logging.getLogger("hermes_cli.auth")


def _scoped_operator_override(*names: str) -> Optional[str]:
    """The first set operator routing override among ``names`` (``NOUS_INFERENCE_BASE_URL``,
    ``HERMES_PORTAL_BASE_URL`` / its ``NOUS_PORTAL_BASE_URL`` alias), resolved through the profile
    secret scope, or None.

    ``get_secret`` already reads ``os.environ`` for a single-profile process, so the only time it
    raises is a multi-profile call that has lost its profile scope. That call has no authority to
    route on the launch profile's value — returning the ambient env there would send a secondary's
    tokens to the launch profile's Portal or inference host — so the override is simply absent.
    Absent is not free: default routing then applies, so a non-production deployment's token is
    spent against the production hosts. One WARNING per lost-scope event names the override; the
    downstream "ignoring invalid portal_base_url" line never says which caller lost its scope.
    """
    from agent.secret_scope import UnscopedSecretError, get_secret
    try:
        for name in names:
            value = get_secret(name)
            if value:
                return value
        return None
    except UnscopedSecretError:
        logger.warning(
            "nous: %s unreadable — no profile secret scope on a multiplexed call; treating the "
            "override as absent (default routing applies). The caller needs a profile scope binding.",
            "/".join(names))
        return None


def _nous_jwt_deadline(claims: dict[str, Any], obtained_at: Any = None) -> Optional[float]:
    """When a JWT stops working, on THIS machine's clock (epoch seconds), or None without ``exp``.

    ``exp`` is the issuer's clock. A PC clock running ahead read a fresh 15-minute token as already
    expired and discarded every sign-in (#157720, #148580), so when the token carries ``iat`` and we
    recorded when it arrived (``obtained_at``, local clock) the deadline is arrival + issued lifetime.
    """
    from hermes_cli.auth import _parse_iso_timestamp
    exp, iat = claims.get("exp"), claims.get("iat")
    if not isinstance(exp, (int, float)):
        return None
    received = _parse_iso_timestamp(obtained_at)
    if isinstance(iat, (int, float)) and received is not None and exp > iat:
        return received + (float(exp) - float(iat))
    return float(exp)


def _nous_status_from_state(
    state: dict[str, Any], *, logged_in: bool, source: str) -> dict[str, Any]:
    """Auth-store-backed Nous status snapshot (shared by the live and refresh-free variants)."""
    from hermes_cli.anon_auth import is_guest_state
    access_token = state.get("access_token")
    account_tier = state.get("account_tier")
    return {
        "logged_in": logged_in, "portal_base_url": state.get("portal_base_url"),
        "inference_base_url": state.get("inference_base_url"),
        "access_expires_at": state.get("expires_at"),
        "agent_key_expires_at": state.get("agent_key_expires_at"),
        "has_refresh_token": bool(state.get("refresh_token")), "access_token": access_token,
        "inference_credential_present": bool(access_token or state.get("agent_key")),
        "credential_source": "auth_store", "source": source,
        # Free tier: display surfaces render it with the free-tier copy, never as an account login.
        "account_tier": account_tier if isinstance(account_tier, str) else None,
        "free_tier": is_guest_state(state)}
