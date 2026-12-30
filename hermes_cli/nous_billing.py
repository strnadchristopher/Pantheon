"""Why a read-only Nous account lookup failed, for the ``/usage`` account views."""

from __future__ import annotations

import urllib.error
from enum import Enum


class BillingLookupFailure(str, Enum):
    """Why a read-only billing/account lookup failed, decided once where the failure is caught."""

    AUTH_REJECTED = "auth_rejected"  # the credential was refused or is missing → sign in again
    RETRYABLE = "retryable"  # outage, timeout, transport, or a refresh the server asked to retry


def classify_billing_lookup_failure(exc: BaseException) -> BillingLookupFailure:
    """Classify a lookup failure from its type and status, never its text."""
    from hermes_cli.auth_constants import AuthError

    link: BaseException | None = exc
    while link is not None:
        if isinstance(link, AuthError):
            return BillingLookupFailure.RETRYABLE if link.retryable else BillingLookupFailure.AUTH_REJECTED
        if isinstance(link, urllib.error.HTTPError):
            return BillingLookupFailure.AUTH_REJECTED if link.code in (401, 403) else BillingLookupFailure.RETRYABLE
        link = link.__cause__
    return BillingLookupFailure.RETRYABLE
