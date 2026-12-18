"""Nous Portal Remote Spending HTTP client.

Thin, fail-loud client for the ``/api/billing/*`` endpoints the terminal billing screens drive.
``nous_account.py`` owns read-only entitlement/balance; this module owns the *write* side: buy
credits, poll a charge, configure auto-reload, change plan. Money is decimal, never float: the
server emits decimal STRINGS (``"142.5"``), parsed with :class:`decimal.Decimal` by callers.
"""

from __future__ import annotations

import json
import os
import time
import urllib.error
import urllib.parse
import urllib.request
from enum import Enum
from typing import Any, Optional

DEFAULT_PORTAL_BASE_URL = "https://portal.nousresearch.com"

DEFAULT_TIMEOUT = 15.0  # tight so a hung portal doesn't freeze the TUI (charge/poll calls are quick)


# --- Typed errors ---


class BillingError(Exception):
    """A billing HTTP call failed; carries server ``error`` code, HTTP ``status``, the ``portalUrl``
    deep-link (present on every gate denial), ``retry_after`` seconds (429/503) and the parsed ``payload``.
    """

    def __init__(
        self, message: str, *, status: Optional[int] = None, error: Optional[str] = None,
        portal_url: Optional[str] = None, retry_after: Optional[int] = None,
        payload: Optional[dict[str, Any]] = None, actor: Optional[str] = None,
        code: Optional[str] = None, recovery: Optional[str] = None,
    ) -> None:
        super().__init__(message)
        self.status, self.error, self.portal_url, self.retry_after = status, error, portal_url, retry_after
        self.payload = payload or {}
        # Remote-Spending contract extras: `actor` (self|admin) on a revoke, `code` (machine code
        # dual-emitted alongside `error`), `recovery` (reconnect|login|enable_account_toggle).
        # Additive — absent on older NAS / unrelated errors.
        self.actor, self.code, self.recovery = actor, code, recovery


class BillingScopeRequired(BillingError):
    """``403 insufficient_scope`` — the held token lacks ``billing:manage``; the lazy step-up trigger
    (catching it kicks off a device-connect requesting the scope — an ADMIN must select "Allow Remote
    Spending"). Also fires mid-session if the scope is stripped on refresh after the user loses ADMIN.
    """


class BillingAuthError(BillingError):
    """``401`` — missing/invalid bearer token (not logged in / expired)."""


class BillingRemoteSpendingRevoked(BillingError):
    """``403 remote_spending_revoked`` — THIS terminal's spending was revoked (still logged in; only
    the money path is cut, unlike ``insufficient_scope``/``session_revoked``). ``actor`` is
    ``"admin"``/``"self"`` (absent → ``"self"``); recovery is **reconnect** (re-consent device-auth).
    """


class BillingSessionRevoked(BillingAuthError):
    """``401 session_revoked`` — the whole session was logged out; recovery is **re-login**. A
    :class:`BillingAuthError` so 401 handling still treats it as not-logged-in, with typed copy.
    """


class BillingTransient(BillingError):
    """Deterministic non-charge outcome: the request definitely did NOT complete at Stripe, so a
    retry after backoff is always safe — never the "maybe charged" ambiguity of a real 5xx/timeout.
    Covers 429 rate limiting, 503 gate-unavailable, Stripe down, and the daily upgrade cap.
    """


class BillingRateLimited(BillingTransient):
    """``429 rate_limited`` or ``503 temporarily_unavailable`` — NOT a payment failure. Carries
    ``retry_after``; never auto-retry-spam (limiter is 5/org/hr + 5/token/hr). A 503 is the gate
    failing closed — back off, do NOT treat as revoked.
    """


class BillingStripeUnavailable(BillingTransient):
    """``503 stripe_unavailable`` — Stripe itself is down; retry using Retry-After. Not our rate
    limiter: surfaces must read ``.error`` and not render "rate limited" copy.
    """


class BillingUpgradeCapExceeded(BillingTransient):
    """``429 upgrade_cap_exceeded`` — the org hit its 5-upgrades/day cap. Same status as the hourly
    ``rate_limited`` cap but no useful short backoff; a sibling (not subclass) of BillingRateLimited.
    """


class BillingLookupFailure(str, Enum):
    """Why a read-only billing/account lookup failed, decided once where the failure is caught."""

    AUTH_REJECTED = "auth_rejected"  # the credential was refused or is missing → sign in again
    RETRYABLE = "retryable"  # outage, timeout, transport, or a refresh the server asked to retry


def classify_billing_lookup_failure(exc: BaseException) -> BillingLookupFailure:
    """Classify a lookup failure from its type and status, never its text.

    Walks the ``__cause__`` chain so a :class:`BillingAuthError` raised over a retryable refresh
    ``AuthError`` (portal 5xx during token refresh) still classifies as RETRYABLE.
    """
    from hermes_cli.auth_constants import AuthError

    link: Optional[BaseException] = exc
    while link is not None:
        if isinstance(link, AuthError):
            return BillingLookupFailure.RETRYABLE if link.retryable else BillingLookupFailure.AUTH_REJECTED
        if isinstance(link, BillingAuthError):
            if isinstance(link.__cause__, AuthError):
                link = link.__cause__
                continue
            return BillingLookupFailure.AUTH_REJECTED
        if isinstance(link, urllib.error.HTTPError) and link.code in (401, 403):
            return BillingLookupFailure.AUTH_REJECTED
        if isinstance(link, (BillingError, urllib.error.HTTPError)):
            return BillingLookupFailure.RETRYABLE
        link = link.__cause__
    return BillingLookupFailure.RETRYABLE


# --- Base-URL + auth resolution ---
