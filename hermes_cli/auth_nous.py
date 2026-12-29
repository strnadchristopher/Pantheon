"""Nous Portal OAuth: device-code login, refresh, shared-store mirroring, JWT selection, status.

Split out of ``hermes_cli/auth.py``; origin helpers are imported lazily inside each function
so ``hermes_cli.auth.<name>`` patches still intercept (and no import cycle).
"""

from __future__ import annotations

import logging
import hashlib
import json
import os
import threading
import time
from contextlib import contextmanager, suppress
from dataclasses import dataclass
from datetime import datetime, UTC
from pathlib import Path
from typing import TYPE_CHECKING, Any, Callable, Optional
from urllib.parse import urlparse
from hermes_cli.nous_session import _nous_jwt_deadline, _scoped_operator_override
from hermes_cli.auth_codex import _pool_entries
from hermes_cli.auth_constants import (
    _decode_jwt_claims, AUTH_LOCK_TIMEOUT_SECONDS, AuthError, DEFAULT_NOUS_INFERENCE_URL,
    DEFAULT_NOUS_PORTAL_URL, NOUS_DEVICE_CODE_SOURCE,
    NOUS_INFERENCE_INVOKE_SCOPE, NOUS_INVOKE_JWT_MIN_TTL_SECONDS, _nous_err)


# Log-record parity with the origin module (caplog tests pin "hermes_cli.auth").
logger = logging.getLogger("hermes_cli.auth")

@dataclass(frozen=True)
class NousDistributionPolicy:
    """Nous capabilities granted to the distribution, independent of profile settings."""

    portal_inference: bool = False


NOUS_DISTRIBUTION_POLICY = NousDistributionPolicy()


def nous_distribution_policy() -> NousDistributionPolicy:
    return NOUS_DISTRIBUTION_POLICY


def _token_fingerprint(token: Any) -> Optional[str]:
    """Return a short hash fingerprint for telemetry without leaking token bytes."""
    cleaned = token.strip() if isinstance(token, str) else ""
    return hashlib.sha256(cleaned.encode("utf-8")).hexdigest()[:12] if cleaned else None


def _oauth_trace(event: str, *, sequence_id: Optional[str] = None, **fields: Any) -> None:
    if os.getenv("HERMES_OAUTH_TRACE", "").strip().lower() not in {"1", "true", "yes", "on"}:
        return
    payload: dict[str, Any] = {"event": event}
    if sequence_id:
        payload["sequence_id"] = sequence_id
    payload.update(fields)
    logger.info("oauth_trace %s", json.dumps(payload, sort_keys=True, ensure_ascii=False))


# Nous agent-key slots; a fresh login persists them as None, quarantine strips them.
_NOUS_EMPTY_AGENT_KEY_FIELDS: dict[str, Any] = {
    "agent_key": None, "agent_key_id": None, "agent_key_expires_at": None,
    "agent_key_expires_in": None, "agent_key_reused": None, "agent_key_obtained_at": None}

_NOUS_STALE_PORTAL_HOSTS: frozenset[str] = frozenset({"api.nousresearch.com"})

def _portal_entitlement_message(capability: str) -> str:
    """Portal entitlement notice for *capability* (fresh account data), "" when unavailable."""
    from hermes_cli.nous_account import (
        format_nous_portal_entitlement_message, get_nous_portal_account_info)
    account_info = get_nous_portal_account_info(force_fresh=True)
    return format_nous_portal_entitlement_message(account_info, capability=capability) or ""


def _format_nous_entitlement_auth_error(error: AuthError) -> str:
    with suppress(Exception):
        if message := _portal_entitlement_message("Nous model access"):
            return message
    return f"{error} Check credits or billing in Nous Portal, then retry."


def _migrate_stale_nous_portal_url(providers: dict[str, Any]) -> None:
    nous = providers.get("nous")
    if not isinstance(nous, dict):
        return
    stored = (nous.get("portal_base_url") or "").strip()
    if stored and urlparse(stored).hostname in _NOUS_STALE_PORTAL_HOSTS:
        logger.warning(
            "auth: migrating stale nous portal_base_url %s -> %s", stored, DEFAULT_NOUS_PORTAL_URL)
        nous["portal_base_url"] = DEFAULT_NOUS_PORTAL_URL


# Allowlist of hosts the Nous Portal proxy will forward inference JWTs to — a bearer sent anywhere
# else would leak. Consulted only for URLs from the NETWORK side (Portal refresh responses);
# the NOUS_INFERENCE_BASE_URL env override bypasses it (documented dev/staging escape hatch, the
# user set it themselves).
_ALLOWED_NOUS_INFERENCE_HOSTS: frozenset[str] = frozenset({"inference-api.nousresearch.com"})

def _nous_inference_host_allowed(hostname: Optional[str]) -> bool:
    """Production hosts always; otherwise only the host the operator named in
    ``NOUS_INFERENCE_BASE_URL``.

    A non-production Portal's refresh response names that environment's inference gateway. The
    Portal-returned value is network provenance, so it does not get bearer-receive authority on
    its own — not even for a Nous-owned host: the operator's explicit override is the authority,
    and the network value is accepted exactly when it agrees with it. Then the persisted endpoint,
    the pricing scope and the proxy all follow the environment the operator chose, and the
    per-turn "refusing inference URL host" warning stops.
    """
    if hostname in _ALLOWED_NOUS_INFERENCE_HOSTS:
        return True
    if not hostname:
        return False
    override = _nous_inference_env_override()
    return override is not None and urlparse(override).hostname == hostname


def _validate_nous_inference_url_from_network(url: Optional[str]) -> Optional[str]:
    """Validate a Portal-returned inference URL against the host allowlist.

    Defense-in-depth: a compromised refresh response (MITM, response injection) could otherwise
    redirect every proxy request — bearing the user's inference JWT — to an attacker endpoint.
    """
    cleaned = url.strip() if isinstance(url, str) else ""
    if not cleaned:
        return None
    try:
        parsed = urlparse(cleaned)
    except Exception:
        return None
    if parsed.scheme != "https":
        logger.warning(
            "nous: refusing non-https inference URL scheme %r from Portal response", parsed.scheme)
        return None
    if not _nous_inference_host_allowed(parsed.hostname):
        logger.warning(
            "nous: refusing inference URL host %r from Portal response "
            "(not in allowlist); falling back to default",
            parsed.hostname)
        return None
    return cleaned.rstrip("/")





def _nous_inference_env_override() -> Optional[str]:
    """User-set ``NOUS_INFERENCE_BASE_URL`` override (trailing slash stripped) or None.

    Documented dev/staging escape hatch; the env source is trusted, so unlike Portal-returned URLs
    it is intentionally NOT gated by the network host allowlist. Read through the profile-aware
    resolver so a multiplexed profile uses its own override and never inherits the default
    profile's process-wide value (#65941).
    """
    from hermes_cli.auth import _optional_base_url
    return _optional_base_url(_scoped_operator_override("NOUS_INFERENCE_BASE_URL"))


def _nous_portal_env_override() -> Optional[str]:
    """``HERMES_PORTAL_BASE_URL`` / ``NOUS_PORTAL_BASE_URL`` override or None.

    Documented dev/staging escape hatch (e.g. hosted agents on the staging Portal). Trusted env
    source: must NOT be gated by ``_NOUS_PORTAL_ALLOWED_HOSTS``, which rejects untrusted
    NETWORK-provided values persisted to auth.json, not operator config. Read through the
    profile secret scope like ``_nous_inference_env_override``: a raw environ read would point a
    multiplexed secondary at the DEFAULT profile's Portal.
    """
    from hermes_cli.auth import _optional_base_url
    return _optional_base_url(_scoped_operator_override("HERMES_PORTAL_BASE_URL", "NOUS_PORTAL_BASE_URL"))


def _nous_portal_base_url(state: dict[str, Any]) -> str:
    """HERMES_PORTAL_BASE_URL / NOUS_PORTAL_BASE_URL is the trusted operator override and wins
    OUTRIGHT, bypassing the host allowlist (which exists to reject an untrusted network-provided
    value, not one the operator configured). Otherwise the stored/default value, allowlist-gated."""
    env_portal_override = _nous_portal_env_override()
    if env_portal_override:
        return env_portal_override.rstrip("/")
    from hermes_cli.auth import _NOUS_PORTAL_ALLOWED_HOSTS, _optional_base_url
    portal_base_url = _optional_base_url(state.get("portal_base_url")) or DEFAULT_NOUS_PORTAL_URL
    portal_base_url = portal_base_url.rstrip("/")
    host = urlparse(portal_base_url).hostname
    if host and host not in _NOUS_PORTAL_ALLOWED_HOSTS:
        logger.warning(
            "auth: ignoring invalid portal_base_url %r (host %r not in allowlist), using default",
            portal_base_url, host)
        return DEFAULT_NOUS_PORTAL_URL
    return portal_base_url


def _scope_values(raw_scope: Any) -> set[str]:
    # OAuth token responses return a space-separated string; collections are kept for JWT ``scp``
    # claims and older stored fixtures.
    scopes: set[str] = set()
    if isinstance(raw_scope, str):
        scopes.update(part for part in raw_scope.replace(",", " ").split() if part.strip())
    elif isinstance(raw_scope, (list, tuple, set, frozenset)):
        scopes.update(*(_scope_values(item) for item in raw_scope if isinstance(item, str)))
    return scopes


def _nous_invoke_jwt_status(
    token: Any, *, scope: Any = None, expires_at: Any = None, obtained_at: Any = None,
    min_ttl_seconds: int = NOUS_INVOKE_JWT_MIN_TTL_SECONDS) -> Optional[str]:
    """Return None when the token can be used for inference, else a reason. *obtained_at* is when
    the token arrived (local clock), so expiry is judged by the token's lifetime, not the clock."""
    from hermes_cli.auth import _is_expiring
    claims = _decode_jwt_claims(token)
    if not claims:
        return "access_token_not_jwt"
    scopes = (_scope_values(scope) | _scope_values(claims.get("scope"))
              | _scope_values(claims.get("scp")))
    if NOUS_INFERENCE_INVOKE_SCOPE not in scopes:
        return "missing_inference_invoke_scope"
    deadline = _nous_jwt_deadline(claims, obtained_at)
    skew = max(0, int(min_ttl_seconds))
    if deadline is not None:
        return "invoke_jwt_expiring" if deadline <= (time.time() + skew) else None
    return "invoke_jwt_expiry_unknown_or_expiring" if _is_expiring(expires_at, skew) else None


def _nous_invoke_jwt_is_usable(
    token: Any, *, scope: Any = None, expires_at: Any = None, obtained_at: Any = None,
    min_ttl_seconds: int = NOUS_INVOKE_JWT_MIN_TTL_SECONDS) -> bool:
    from hermes_cli.auth import _nous_invoke_jwt_status
    return _nous_invoke_jwt_status(
        token, scope=scope, expires_at=expires_at, obtained_at=obtained_at,
        min_ttl_seconds=min_ttl_seconds) is None


NOUS_SHARED_STORE_FILENAME = "nous_auth.json"
_nous_shared_lock_holder = threading.local()


def _nous_shared_auth_dir() -> Path:
    """Directory of the shared Nous token store: ``HERMES_SHARED_AUTH_DIR`` or ``<root>/shared/``.

    Outside any named profile so all profiles share it (``pantheon --profile X auth add nous --type
    oauth`` one-tap imports it). Written on login AND every runtime refresh so the refresh_token
    stays current across profiles; a stale token just falls back to device-code.
    """
    override = os.getenv("HERMES_SHARED_AUTH_DIR", "").strip()
    if override:
        return Path(override).expanduser()
    from hermes_constants import get_default_hermes_root
    return get_default_hermes_root() / "shared"


def _nous_shared_store_path() -> Path:
    path = _nous_shared_auth_dir() / NOUS_SHARED_STORE_FILENAME
    # Seat belt (mirrors the _auth_file_path() guard): under pytest, refuse a path under the real
    # user's Hermes root so a test that forgot HERMES_SHARED_AUTH_DIR fails loudly instead of
    # corrupting cross-profile state.
    if os.environ.get("PYTEST_CURRENT_TEST"):
        from hermes_constants import get_default_hermes_root
        real_home_shared = (
            get_default_hermes_root() / "shared" / NOUS_SHARED_STORE_FILENAME).resolve(strict=False)
        try:
            resolved = path.resolve(strict=False)
        except Exception:
            resolved = path
        if resolved == real_home_shared:
            raise RuntimeError(
                f"Refusing to touch real user shared Nous auth store during test run: "
                f"{path}. Set HERMES_SHARED_AUTH_DIR to a tmp_path in your test fixture.")
    return path


@contextmanager
def _nous_shared_store_lock(timeout_seconds: float = AUTH_LOCK_TIMEOUT_SECONDS):
    """Cross-profile lock for the shared Nous OAuth store.

    Lock ordering invariant: if both this and ``_auth_store_lock`` need to be held, acquire
    ``_auth_store_lock`` FIRST. All runtime refresh paths follow this order.
    """
    from hermes_cli.auth import _file_lock
    try:
        lock_path = _nous_shared_store_path().with_suffix(".lock")
    except RuntimeError:
        yield  # No HERMES_HOME yet (pre-setup): fall through without locking.
        return
    with _file_lock(
        lock_path, _nous_shared_lock_holder, timeout_seconds,
        f"Timed out waiting for shared Nous auth lock ({lock_path})"):
        yield


def _clear_shared_nous_state(reason: str) -> None:
    """Remove the shared Nous OAuth store after a terminal token failure."""
    try:
        with _nous_shared_store_lock():
            _nous_shared_store_path().unlink(missing_ok=True)
        _oauth_trace("nous_shared_store_cleared", reason=reason)
    except Exception as exc:
        logger.debug("Failed to clear shared Nous auth store: %s", exc)


def _quarantine_forensics(state: dict[str, Any], error: AuthError, reason: str) -> dict[str, Any]:
    """Redaction-safe forensic record for a quarantine: fingerprints, sizes and booleans only.

    NEVER include a raw token/agent_key (credential-shaped literals get corrupted in logs). The
    12-char SHA-256 prefix correlates to NAS's refreshTokenHash without leaking the secret;
    provenance is client_id + agent_key_id (Nous state has no session_id).
    """
    from hermes_cli.auth import _auth_file_path
    forensic: dict[str, Any] = {
        "reason": reason, "error_code": error.code, "client_id": state.get("client_id"),
        "agent_key_id": state.get("agent_key_id"),
        "refresh_token_fp": _token_fingerprint(state.get("refresh_token"))}
    # On-disk integrity of the auth store at the moment of quarantine.
    try:
        auth_path = _auth_file_path()
        forensic["auth_json_path"] = str(auth_path)
        try:
            st = os.stat(auth_path)
            forensic.update(
                auth_json_size=st.st_size, auth_json_mtime=st.st_mtime, auth_json_exists=True)
        except FileNotFoundError:
            forensic["auth_json_exists"] = False
    except Exception as exc:  # pragma: no cover - never let logging break quarantine
        forensic["auth_json_stat_error"] = repr(exc)
    # Was the token already past its own expiry when it was rejected?
    already_expired: Optional[bool] = None
    expires_at_raw = state.get("expires_at")
    if isinstance(expires_at_raw, str) and expires_at_raw:
        try:
            parsed = datetime.fromisoformat(expires_at_raw)
            already_expired = (parsed.replace(tzinfo=parsed.tzinfo or UTC)
                               < datetime.now(UTC))
        except ValueError:
            already_expired = None
    forensic["token_already_expired"] = already_expired
    return forensic


def _quarantine_nous_oauth_state(state: dict[str, Any], error: AuthError, *, reason: str) -> None:
    """Keep routing metadata but remove dead OAuth material so it is not replayed.

    Only for terminal errors (``*_refresh_failed`` = HTTP 400/401/403 invalid_grant / revoked /
    refresh_token_reused; ``*_auth_missing_refresh_token``), all ``relogin_required=True`` —
    transient 429/5xx never quarantine.
    """
    from hermes_cli.auth import _FLAT_OAUTH_TOKEN_KEYS, _last_auth_error_marker
    # Forensics BEFORE clearing token material: a hosted agent quarantined here is otherwise only
    # visible as a later "No access token found" WARNING, too late to root-cause. Managed log
    # drains may be WARNING-only, so this MUST be logger.warning.
    logger.warning(
        "Nous OAuth state quarantined (terminal auth death): %s",
        json.dumps(_quarantine_forensics(state, error, reason), sort_keys=True, ensure_ascii=False))
    for key in (*_FLAT_OAUTH_TOKEN_KEYS, *_NOUS_EMPTY_AGENT_KEY_FIELDS):
        state.pop(key, None)
    state["last_auth_error"] = _last_auth_error_marker("nous", error, reason=reason)
    _clear_shared_nous_state(reason)


def _quarantine_nous_pool_entries(
    auth_store: dict[str, Any], error: AuthError, *, reason: str) -> bool:
    """Remove singleton-seeded Nous pool entries that contain dead OAuth state."""
    entries = _pool_entries(auth_store, "nous")
    if entries is None:
        return False
    singleton_sources = {NOUS_DEVICE_CODE_SOURCE, f"manual:{NOUS_DEVICE_CODE_SOURCE}"}
    retained = [
        e for e in entries if not (isinstance(e, dict) and e.get("source") in singleton_sources)]
    removed = len(retained) != len(entries)
    if removed:
        auth_store["credential_pool"]["nous"] = retained
        _oauth_trace("nous_pool_device_code_quarantined", reason=reason, error_code=error.code)
    return removed


    # grant_obtained_at is deliberately NOT derived here and NOT re-stamped: it dates the
    # GRANT, which no access-token refresh can extend or reset. A state that predates the
    # field stays without one — obtained_at is rewritten by every refresh, so inferring
    # approval from it would advertise a deadline up to a full grant-period later than reality
    # (#135518 review). Unknown stays unknown until a device-code login records it.


def _agent_key_is_usable(state: dict[str, Any], min_ttl_seconds: int) -> bool:
    from hermes_cli.auth import _nonempty_str
    key = state.get("agent_key")
    return _nonempty_str(key) and _nous_invoke_jwt_is_usable(
        key, scope=state.get("scope"), expires_at=state.get("agent_key_expires_at"),
        obtained_at=state.get("agent_key_obtained_at"), min_ttl_seconds=max(0, int(min_ttl_seconds)))


def public_api_credentials(*, api_key: str | None = None, base_url: str | None = None) -> dict[str, Any]:
    """Resolve only an operator-supplied key for the public, credit-billed API."""
    from agent.secret_scope import get_secret
    from hermes_cli.route_identity import normalize_route_base_url

    key = api_key or get_secret("NOUS_API_KEY")
    key = key.strip() if isinstance(key, str) else ""
    base = normalize_route_base_url(base_url or _nous_inference_env_override() or DEFAULT_NOUS_INFERENCE_URL)
    if base != normalize_route_base_url(DEFAULT_NOUS_INFERENCE_URL):
        raise _nous_err("Use a named custom provider for a different Nous endpoint.", "nous_custom_endpoint_required")
    if not key or _decode_jwt_claims(key):
        raise _nous_err("Set NOUS_API_KEY for the credit-billed Nous public API.", "nous_public_key_required")
    return {"provider": "nous", "base_url": DEFAULT_NOUS_INFERENCE_URL, "api_key": key,
            "source": "nous-public-api"}


def resolve_nous_runtime_credentials(
    *, timeout_seconds: float = 15.0, insecure: Optional[bool] = None,
    ca_bundle: Optional[str] = None, force_refresh: bool = False,
    stale_access_token: Optional[str] = None) -> dict[str, Any]:
    """Reject legacy Portal credentials without redeeming or modifying them."""
    raise _nous_err("Select the Nous public API and supply your own NOUS_API_KEY.", "nous_client_not_approved")


def _empty_nous_auth_status() -> dict[str, Any]:
    return {
        "logged_in": False, "portal_base_url": None, "inference_base_url": None,
        "access_expires_at": None, "agent_key_expires_at": None, "has_refresh_token": False,
        "inference_credential_present": False, "credential_source": None}


def _terminal_quarantine_marker(state: dict[str, Any]) -> Optional[dict[str, Any]]:
    """The persisted ``last_auth_error`` when it is a terminal quarantine with no credential left.

    Only terminal while there is no usable credential: if a later login repopulated tokens the stale
    marker must not keep reporting terminal.
    """
    last_err = state.get("last_auth_error")
    if (isinstance(last_err, dict) and last_err.get("relogin_required")
            and not (state.get("access_token") or state.get("refresh_token"))):
        return last_err
    return None


def get_nous_auth_status_local() -> dict[str, Any]:
    return _empty_nous_auth_status()


NOUS_SESSION_UNKNOWN = "unknown"


def get_nous_session_validity() -> str:
    return NOUS_SESSION_UNKNOWN


def _pool_first_oauth_status(
    provider_id: str, *, is_expiring: Callable[[str, int], bool], auth_mode: str,
    resolve: Callable[[], dict[str, Any]],
    on_pool_miss: Optional[Callable[[], Optional[dict[str, Any]]]] = None) -> dict[str, Any]:
    """Status snapshot for a store-backed OAuth provider (Codex, xAI).

    Pool first (where `pantheon auth` / `pantheon model` store device_code tokens), then
    *on_pool_miss* for a pool-derived degraded status, then the legacy state via *resolve*.

    The pool read is an observation (``peek``), not a lease: ``select()`` refreshes an expiring
    single-use token and, when that speculative POST fails transiently, benches the entry with a
    persisted cooldown — every credential-gated listing (``/model`` picker, doctor) then shows the
    provider as unconfigured while the runtime resolver still serves it. Refreshing stays with the
    runtime resolver reached through *resolve*, whose failures persist nothing.
    """
    from hermes_cli.auth import _auth_file_path
    try:
        from agent.credential_pool import load_pool
        pool = load_pool(provider_id)
        if pool and pool.has_credentials():
            entry = pool.peek()
            if entry is not None:
                api_key = (
                    getattr(entry, "runtime_api_key", None) or getattr(entry, "access_token", ""))
                if api_key and not is_expiring(api_key, 0):
                    return {
                        "logged_in": True, "auth_store": str(_auth_file_path()),
                        "last_refresh": getattr(entry, "last_refresh", None),
                        "auth_mode": auth_mode,
                        "source": f"pool:{getattr(entry, 'label', 'unknown')}", "api_key": api_key,
                        # The host this entry's key belongs to, so a caller never pairs it with
                        # another provider default (#121486).
                        "base_url": str(getattr(entry, "runtime_base_url", None)
                                        or getattr(entry, "base_url", None) or "").rstrip("/")}
            if on_pool_miss is not None and (degraded := on_pool_miss()):
                return degraded
    except Exception:
        pass
    try:
        creds = resolve()
        return {
            "logged_in": True, "auth_store": str(_auth_file_path()),
            "last_refresh": creds.get("last_refresh"),
            "auth_mode": creds.get("auth_mode"), "source": creds.get("source"),
            "api_key": creds.get("api_key"), "base_url": creds.get("base_url") or ""}
    except AuthError as exc:
        return {"logged_in": False, "auth_store": str(_auth_file_path()), "error": str(exc)}
