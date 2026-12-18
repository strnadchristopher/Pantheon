"""Generic managed-tool gateway helpers for Nous-hosted vendor passthroughs."""

from __future__ import annotations

import json
import logging
import os
from dataclasses import dataclass
from typing import Any, Callable, Optional

from hermes_constants import get_hermes_home
from tools.tool_backend_helpers import managed_nous_tools_enabled

logger = logging.getLogger(__name__)

_DEFAULT_TOOL_GATEWAY_DOMAIN = "nousresearch.com"
_DEFAULT_TOOL_GATEWAY_SCHEME = "https"
_NOUS_ACCESS_TOKEN_REFRESH_SKEW_SECONDS = 120


@dataclass(frozen=True)
class ManagedToolGatewayConfig:
    vendor: str
    gateway_origin: str
    nous_user_token: str
    managed_mode: bool


def _clean(value: object) -> Optional[str]:
    """*value* stripped when it is a non-blank string, else None."""
    return value.strip() if isinstance(value, str) and value.strip() else None


def auth_json_path():
    """Return the Hermes auth store path, respecting HERMES_HOME overrides."""
    return get_hermes_home() / "auth.json"


def _read_user_token_override() -> Optional[str]:
    """Read the TOOL_GATEWAY_USER_TOKEN override through the secret scope. Scope verdict is authoritative
    when installed (a scoped miss must NOT borrow the process env under multiplex); ``os.environ`` only
    when unscoped. Any non-UnscopedSecretError failure propagates -- a failed scoped read must never
    silently borrow the ambient env."""
    from agent.secret_scope import UnscopedSecretError, get_secret

    try:
        explicit = get_secret("TOOL_GATEWAY_USER_TOKEN")
    except UnscopedSecretError:
        explicit = os.getenv("TOOL_GATEWAY_USER_TOKEN")
    return _clean(explicit)


def peek_nous_access_token() -> Optional[str]:
    """Read an operator-supplied Tool Gateway token."""
    return _read_user_token_override()


def read_nous_access_token() -> Optional[str]:
    return _read_user_token_override()


def get_tool_gateway_scheme() -> str:
    """Return configured shared gateway URL scheme."""
    scheme = os.getenv("TOOL_GATEWAY_SCHEME", "").strip().lower() or _DEFAULT_TOOL_GATEWAY_SCHEME
    if scheme not in {"http", "https"}:
        raise ValueError("TOOL_GATEWAY_SCHEME must be 'http' or 'https'")
    return scheme


def build_vendor_gateway_url(vendor: str) -> str:
    """Return the gateway origin for a specific vendor."""
    if explicit_vendor_url := os.getenv(f"{vendor.upper().replace('-', '_')}_GATEWAY_URL", "").strip().rstrip("/"):
        return explicit_vendor_url
    shared_domain = os.getenv("TOOL_GATEWAY_DOMAIN", "").strip().strip("/") or _DEFAULT_TOOL_GATEWAY_DOMAIN
    return f"{get_tool_gateway_scheme()}://{vendor}-gateway.{shared_domain}"


def build_vendor_passthrough_url(vendor: str) -> str:
    """The vendor's route on the tool gateway host itself (``tool-gateway.<domain>/api/passthrough/<vendor>``),
    for vendors the portal serves as a path rather than a ``<vendor>-gateway`` host. The same
    ``<VENDOR>_GATEWAY_URL`` override wins."""
    if explicit_vendor_url := os.getenv(f"{vendor.upper().replace('-', '_')}_GATEWAY_URL", "").strip().rstrip("/"):
        return explicit_vendor_url
    return f"{build_vendor_gateway_url('tool')}/api/passthrough/{vendor}"


def _vendor_gateway(vendor: str, gateway_builder, token_reader) -> Optional[ManagedToolGatewayConfig]:
    gateway_origin = (gateway_builder or build_vendor_gateway_url)(vendor)
    nous_user_token = (token_reader or read_nous_access_token)()
    if not gateway_origin or not nous_user_token:
        return None
    return ManagedToolGatewayConfig(vendor=vendor, gateway_origin=gateway_origin, nous_user_token=nous_user_token, managed_mode=True)


def resolve_managed_tool_gateway(
    vendor: str, gateway_builder: Optional[Callable[[str], str]] = None,
    token_reader: Optional[Callable[[], Optional[str]]] = None) -> Optional[ManagedToolGatewayConfig]:
    """Resolve shared managed-tool gateway config for a vendor (entitled accounts only)."""
    if not managed_nous_tools_enabled():
        return None
    return _vendor_gateway(vendor, gateway_builder, token_reader)


def resolve_free_search_gateway(token_reader: Optional[Callable[[], Optional[str]]] = None) -> Optional[ManagedToolGatewayConfig]:
    """Resolve fast search with the explicitly configured gateway token."""
    return _vendor_gateway("perplexity", None, token_reader)


def is_managed_tool_gateway_ready(
    vendor: str, gateway_builder: Optional[Callable[[str], str]] = None,
    token_reader: Optional[Callable[[], Optional[str]]] = None) -> bool:
    """True when a gateway URL and a likely-usable Nous token are present. Defaults to
    :func:`peek_nous_access_token` (no OAuth refresh); callers about to make a real request use
    :func:`resolve_managed_tool_gateway` instead."""
    return resolve_managed_tool_gateway(vendor, gateway_builder=gateway_builder, token_reader=token_reader or peek_nous_access_token) is not None


@dataclass(frozen=True)
class NousRouteReadiness:
    """Whether this profile's Nous login can use one managed route, read passively (never refreshes
    the login, never fetches): the one check every managed voice route shares (speech-to-text,
    GPT-Live), so the same login reads the same for each wherever the routes' coverage is the same
    (an expired login is judged against the route's own coverage too). A call resolves the login
    for real."""
    vendor: str
    # The account as this machine knows it (``local_nous_portal_account_info``); None = unknown.
    account: Optional[Any]
    # The route's URL with the peeked token; None without a token (or a URL).
    gateway: Optional[ManagedToolGatewayConfig]
    # An expired login the next real request refreshes: startable, not verified yet.
    refresh: bool

    @property
    def entitled(self) -> bool:
        return self.refresh or bool(self.account and self.account.logged_in
                                    and self.account.tool_gateway_entitled_for(self.vendor))

    @property
    def ready(self) -> bool:
        return self.gateway is not None and self.entitled


def nous_route_readiness(vendor: str, gateway_builder: Optional[Callable[[str], str]] = None) -> NousRouteReadiness:
    """:class:`NousRouteReadiness` for ``vendor``'s route. Raises ``ValueError`` for a bad
    ``TOOL_GATEWAY_SCHEME``."""
    from hermes_cli import nous_account  # health: allow PLC0415 -- the account module pulls in auth

    account = nous_account.local_nous_portal_account_info()
    refresh = account is None and nous_account.nous_login_refreshable(vendor)
    return NousRouteReadiness(vendor, account, _vendor_gateway(vendor, gateway_builder, peek_nous_access_token), refresh)
