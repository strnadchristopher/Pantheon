"""Normalized Nous Portal account entitlement helpers."""

from __future__ import annotations

import hashlib
import json
import logging
import threading
import time
import urllib.request
from dataclasses import dataclass, field, fields
from datetime import datetime, timezone, UTC
from typing import Any, Literal, Optional

from hermes_cli.nous_billing import BillingLookupFailure, classify_billing_lookup_failure


NousAccountInfoSource = Literal["jwt", "account_api", "inference_key", "none", "error"]

# Free tool-pool coverage categories, byte-aligned with the Portal's TOOL_COVERAGE_CATEGORIES
# (minted into `tool_access.coverage` on the JWT and /api/oauth/account). `fal-video` is
# intentionally excluded from the pool.
TOOL_COVERAGE_CATEGORIES = ("firecrawl", "fal", "fal-video", "openai-audio", "browser-use", "modal")

@dataclass(frozen=True)
class NousPortalSubscriptionInfo:
    plan: Optional[str] = None
    tier: Optional[int] = None
    monthly_charge: Optional[float] = None
    monthly_credits: Optional[float] = None
    current_period_end: Optional[str] = None
    credits_remaining: Optional[float] = None
    rollover_credits: Optional[float] = None


@dataclass(frozen=True)
class NousPaidServiceAccessInfo:
    allowed: Optional[bool] = None
    paid_access: Optional[bool] = None
    reason: Optional[str] = None
    organisation_id: Optional[str] = None
    effective_at_ms: Optional[int] = None
    has_active_subscription: Optional[bool] = None
    active_subscription_is_paid: Optional[bool] = None
    subscription_tier: Optional[int] = None
    subscription_monthly_charge: Optional[float] = None
    subscription_credits_remaining: Optional[float] = None
    purchased_credits_remaining: Optional[float] = None
    total_usable_credits: Optional[float] = None
    member_spend_cap_exceeded: Optional[bool] = None
    member_spend_cap_usd: Optional[float] = None
    member_spend_usd: Optional[float] = None
    member_spend_cap_remaining_usd: Optional[float] = None


@dataclass(frozen=True)
class NousUsageWindowInfo:
    """Portal ``usage_window`` block: a usage-window plan's allowances (``gauges``, the server's list in
    display order; see agent/usage_gauges.py), auto top-up, a paused reason while the plan's renewal is
    unpaid, and the plan's picks. Absent from the account body for every other account."""

    # The server's allowance list (agent.usage_gauges.WindowGauge). None when the portal sends none.
    gauges: Optional[tuple[Any, ...]] = None
    # The plan's recommended picks, in order: pickers list them first, and they are the
    # models a limit line suggests. Every model is usable on the plan.
    featured_model_ids: Optional[tuple[str, ...]] = None
    auto_top_up_enabled: Optional[bool] = None
    paused_reason: Optional[str] = None
    # The account's "Keep going on credits" setting; None from a portal
    # that predates it (top-up is spent then, as before).
    keep_going_on_credits: Optional[bool] = None


@dataclass(frozen=True)
class NousToolAccessInfo:
    """Free tool-pool entitlement (Portal ``tool_access``), decoupled from paid/billing access.

    ``enabled``: a positive pool balance is live and not gated off; ``coverage``: tool category ->
    whether the pool funds it (FAL video is excluded).
    """

    enabled: bool = False
    coverage: dict[str, bool] = field(default_factory=dict)


_ANON_ACCOUNT_TIER = "anonymous"
# Every billing / top-up / entitlement surface says exactly this for the free tier (R-USR-1).
FREE_TIER_NEEDS_ACCOUNT = "This needs a Nous account. Run `hermes auth upgrade`."
FREE_TIER_NEEDS_ACCOUNT_CHAT = "This needs a Nous account. Use /login to sign in."


def _is_anonymous_tier(account_info: Optional[NousPortalAccountInfo]) -> bool:
    return account_info is not None and account_info.is_anonymous_tier


def _normalize_tier(value: object) -> str:
    """Tier claims arrive verbatim from the JWT claim or the account payload, neither of which
    strips or casefolds. Compare them normalized so casing or padding can never turn the
    anonymous tier into a registered one."""
    return value.strip().lower() if isinstance(value, str) else ""


@dataclass(frozen=True)
class NousPortalAccountInfo:
    logged_in: bool
    source: NousAccountInfoSource
    fresh: bool
    user_id: Optional[str] = None
    org_id: Optional[str] = None
    org_slug: Optional[str] = None
    org_name: Optional[str] = None
    client_id: Optional[str] = None
    product_id: Optional[str] = None
    nous_client: Optional[str] = None
    portal_base_url: Optional[str] = None
    inference_base_url: Optional[str] = None
    inference_credential_present: bool = False
    credential_source: Optional[str] = None
    expires_at: Optional[datetime] = None
    email: Optional[str] = None
    privy_did: Optional[str] = None
    subscription: Optional[NousPortalSubscriptionInfo] = None
    paid_service_access: Optional[bool] = None
    paid_service_access_info: Optional[NousPaidServiceAccessInfo] = None
    tool_access: Optional[NousToolAccessInfo] = None
    # Portal ``usage_window`` (account API only): None for every account not on a usage-window plan.
    usage_window: Optional[NousUsageWindowInfo] = None
    raw_claims: Optional[dict[str, Any]] = None
    raw_account: Optional[dict[str, Any]] = None
    error: Optional[str] = None
    # Set with ``source="error"``: whether the failed lookup was a refused credential or an outage.
    failure: Optional[BillingLookupFailure] = None
    # NAS account tier claim; ``"anonymous"`` is the free tier (no Nous account behind it).
    account_tier: Optional[str] = None
    # Portal ``managed_tools`` (JWT claim and account API): the portal has enabled connectors for
    # this account. ``None`` = the portal did not say (a token minted before the claim shipped).
    managed_tools: Optional[bool] = None

    @property
    def is_paid(self) -> bool:
        return self.paid_service_access is True

    @property
    def is_anonymous_tier(self) -> bool:
        """The free tier: no Nous account, so no billing, credits, or entitlement to speak of.
        Compared case- and whitespace-insensitively — the claim is wire data."""
        return _normalize_tier(self.account_tier) == _ANON_ACCOUNT_TIER

    @property
    def is_free_tier(self) -> bool:
        return self.paid_service_access is False

    @property
    def tool_gateway_entitled(self) -> bool:
        """Paid access OR a live free tool pool; use ``tool_gateway_entitled_for`` per category."""
        return self.paid_service_access is True or bool(self.tool_access and self.tool_access.enabled)

    def tool_gateway_entitled_for(self, category: str) -> bool:
        """Paid users are entitled everywhere; pool users only where ``coverage[category]`` is true."""
        ta = self.tool_access
        return self.paid_service_access is True or bool(ta and ta.enabled and ta.coverage.get(category) is True)

    @property
    def managed_tools_rolled_out(self) -> bool:
        """Only a literal ``true`` from the portal counts; absent and unknown both read as out."""
        return self.managed_tools is True


def nous_portal_billing_url(account_info: Optional[NousPortalAccountInfo] = None) -> str:
    """Return the billing URL for a normalized Nous account snapshot."""
    try:
        from hermes_cli.auth import DEFAULT_NOUS_PORTAL_URL
    except Exception:
        DEFAULT_NOUS_PORTAL_URL = "https://portal.nousresearch.com"

    base = account_info.portal_base_url if account_info is not None else None
    if not _nonblank(base):
        base = DEFAULT_NOUS_PORTAL_URL
    return f"{base.rstrip('/')}/billing"


def nous_portal_topup_url(account_info: Optional[NousPortalAccountInfo] = None) -> str:
    """Portal top-up URL (``?topup=open`` auto-opens the top-up modal).

    Prefers the org-pinned ``{base}/orgs/{slug}/billing`` (skips the legacy shim's multi-org
    re-resolution); falls back to ``{base}/billing`` when ``org_slug`` is null — never
    ``/orgs/None/billing``.
    """
    base = nous_portal_billing_url(account_info)[: -len("/billing")]
    slug = getattr(account_info, "org_slug", None) if account_info is not None else None
    if _nonblank(slug):
        from urllib.parse import quote

        return f"{base}/orgs/{quote(slug.strip(), safe='')}/billing?topup=open"
    return f"{base}/billing?topup=open"


def format_usage_window_block_guidance(account_info: Optional[NousPortalAccountInfo]) -> Optional[str]:
    """Next step after a usage-window 402: the credits step from :func:`agent.plan_limits.credits_action`
    (turn on Keep going, add credits, or both), plus the auto top-up nudge when it is off. None for every
    account not on a usage-window plan, so the credit-grant guidance is unchanged. A paused plan points
    at the card, not at a top-up."""
    window = getattr(account_info, "usage_window", None) if account_info is not None else None
    # A partial/empty block is not a window plan (same completeness rule as the credits seed).
    from agent.credits_tracker import _window_seed_fields
    if _window_seed_fields(window) is None:
        return None
    if paused := getattr(window, "paused_reason", None):
        # A paused plan bills credits whatever the setting says: no credits is why this 402 came.
        from agent.usage_gauges import paused_for_payment
        fix = "Update your card to restore included usage" if paused_for_payment(paused) else "Included usage is paused"
        return f"{fix}, or add credits to keep going now: {nous_portal_billing_url(account_info)}"
    from agent.plan_limits import ADD_CREDITS_AND_KEEP_GOING, USE_CREDITS, credits_action
    purchased = getattr(account_info.paid_service_access_info, "purchased_credits_remaining", None)
    action = credits_action(getattr(window, "keep_going_on_credits", None),
                            int(purchased * 1_000_000) if isinstance(purchased, (int, float)) else None)
    if action == USE_CREDITS:
        return f"Turn on Keep going in /billing topup to use your credits now: {nous_portal_billing_url(account_info)}"
    if action == ADD_CREDITS_AND_KEEP_GOING:
        # With the setting off the gateway refuses whatever the balance, so a top-up alone won't do.
        return f"Add credits and turn on Keep going in /billing topup to keep going now: {nous_portal_billing_url(account_info)}"
    lines = [f"Add credits to keep going now: {nous_portal_topup_url(account_info)}"]
    if getattr(window, "auto_top_up_enabled", None) is False:
        lines.append("Turn on auto top-up in the same place so this doesn't stop you next time.")
    return "\n".join(lines)


def format_nous_portal_entitlement_message(
    account_info: Optional[NousPortalAccountInfo], *, capability: str = "this feature",
    include_refresh_hint: bool = True, coverage_category: Optional[str] = None,
    in_chat: bool = False,
) -> Optional[str]:
    """User-facing guidance for a missing Nous tool-gateway entitlement; ``None`` when entitled.

    Entitled = paid access OR a live free pool that covers it (normalized fields, not price:
    purchased credits without a subscription count as paid, an exhausted paid subscription does
    not). ``coverage_category`` scopes the check to one category; an otherwise-entitled user whose
    access doesn't fund it gets a neutral billing nudge, never an "exhausted" message. The
    pool-vs-paid distinction is never surfaced.
    """
    if _is_anonymous_tier(account_info):
        return FREE_TIER_NEEDS_ACCOUNT_CHAT if in_chat else FREE_TIER_NEEDS_ACCOUNT
    billing_url = nous_portal_billing_url(account_info)

    if account_info is not None:
        if coverage_category is not None:
            if account_info.tool_gateway_entitled_for(coverage_category):
                return None
            if account_info.tool_gateway_entitled:
                return (
                    f"{capability} isn't included with your current Nous Portal access. "
                    f"Add credits or a subscription to enable it at {billing_url}."
                )
        elif account_info.tool_gateway_entitled:
            return None
    if account_info is None:
        return (
            f"Hermes could not verify your Nous Portal entitlement, so {capability} is unavailable. "
            f"Run `hermes model` to refresh your login, or check billing at {billing_url}."
        )
    if not account_info.logged_in:
        if account_info.inference_credential_present:
            return (
                f"Nous inference credentials are configured, but Hermes cannot verify your Nous Portal "
                f"paid access for {capability}. Log in with `hermes model` to enable Portal-managed "
                f"features. Billing and credits are managed at {billing_url}."
            )
        return (
            f"Log in to Nous Portal to use {capability}: run `hermes model`. "
            f"Billing and credits are managed at {billing_url}."
        )
    if account_info.paid_service_access is None:
        detail = f"Hermes could not verify your Nous Portal paid access, so {capability} is unavailable."
        if account_info.error:
            detail += f" Account lookup failed: {account_info.error}."
        if include_refresh_hint:
            detail += " Run `hermes model` to refresh your session."
        return detail + f" Check billing at {billing_url}."
    access = account_info.paid_service_access_info
    reason = access.reason if access else None
    if reason == "account_missing":
        return (
            f"Hermes could not find a Nous Portal account or organisation for this login, so {capability} "
            f"is unavailable. Run `hermes model` to authenticate again; if the problem persists, contact Nous support."
        )
    if reason == "no_usable_credits" or account_info.paid_service_access is False:
        message = _no_paid_access_message(account_info, capability, billing_url, in_chat=in_chat)
        if include_refresh_hint and not account_info.fresh:
            message += " If you recently bought credits, run `hermes model` to refresh Hermes."
        return message
    return (
        f"Your Nous Portal account does not currently have paid service access, "
        f"so {capability} is unavailable. Add credits or update billing at {billing_url}."
    )


def _no_paid_access_message(
    account_info: NousPortalAccountInfo, capability: str, billing_url: str, *, in_chat: bool = False,
) -> str:
    if _is_anonymous_tier(account_info):
        return FREE_TIER_NEEDS_ACCOUNT_CHAT if in_chat else FREE_TIER_NEEDS_ACCOUNT
    access = account_info.paid_service_access_info or NousPaidServiceAccessInfo()
    active, paid = access.has_active_subscription, access.active_subscription_is_paid
    labelled = (
        ("usable", access.total_usable_credits),
        ("subscription", access.subscription_credits_remaining),
        ("purchased", access.purchased_credits_remaining),
    )
    parts = [f"{label} ${amount:.2f}" for label, amount in labelled if amount is not None]
    credit_detail = f" ({', '.join(parts)})" if parts else ""
    if access.member_spend_cap_exceeded:
        cap, spent = access.member_spend_cap_usd, access.member_spend_usd
        cap_detail = ""
        if cap is not None and spent is not None:
            cap_detail = f" Your organisation's per-member spend cap is ${cap:.2f} and you've spent ${spent:.2f} of it."
        elif cap is not None:
            cap_detail = f" Your organisation's per-member spend cap is ${cap:.2f}."
        return (
            f"Your Nous Portal access is paused because you've exceeded the per-member spend cap set by "
            f"your organisation.{cap_detail}{credit_detail} Ask your organisation admin to raise the "
            f"member spend cap at {billing_url}, then run `hermes model` to refresh."
        )
    if active and paid:
        return (
            f"Your Nous Portal credits are exhausted{credit_detail}, so {capability} is unavailable. "
            f"Top up or renew credits at {billing_url}."
        )
    if active and paid is False:
        return (
            f"Your current Nous Portal plan does not include paid service access, "
            f"so {capability} is unavailable. Upgrade or add credits at {billing_url}."
        )
    if active is False:
        return (
            f"Your Nous Portal account has no active subscription or usable credits{credit_detail}, "
            f"so {capability} is unavailable. Subscribe or add credits at {billing_url}."
        )
    return (
        f"Your Nous Portal account has no usable paid credits{credit_detail}, so "
        f"{capability} is unavailable. Add credits or update billing at {billing_url}."
    )


def get_nous_portal_account_info(*, force_fresh: bool = False, min_jwt_ttl_seconds: int = 60) -> NousPortalAccountInfo:
    """Return the signed-out account state without inspecting stored Portal credentials."""
    return NousPortalAccountInfo(logged_in=False, source="none", fresh=False)


def nous_policy_present() -> Optional[bool]:
    return None


def cached_nous_portal_account_info(*, any_age: bool = False) -> Optional[NousPortalAccountInfo]:
    return None


def local_nous_portal_account_info() -> Optional[NousPortalAccountInfo]:
    return None


def nous_login_refreshable(category: str) -> bool:
    return False


def stored_token_account_info() -> Optional[NousPortalAccountInfo]:
    return None


def nous_token_account(access_token: str) -> Optional[str]:
    """The account a Nous access token belongs to (its user and org claims, which a refresh keeps),
    or None for a token that does not say (opaque, or no user claim). Read from the token alone."""
    from hermes_cli.auth_constants import _decode_jwt_claims

    claims = _decode_jwt_claims(access_token)
    sub, org = claims.get("sub"), claims.get("org_id")
    return f"{sub}:{org if _nonblank(org) else ''}" if _nonblank(sub) else None


def nous_policy_notice(*, removed: bool) -> str:
    """One-line notice for a list the org's policy narrowed, else ``""``.

    Blocked models are omitted, which reads as "unsupported"; this says which it is without
    enumerating them. ``removed`` must reflect whether the filter actually dropped anything — the
    catalog read fails open, so the claim alone would label a full list as filtered.
    """
    if not removed or nous_policy_present() is not True:
        return ""
    return (
        "Your organization restricts which models are available — "
        "models outside its policy are not listed."
    )


def resolve_nous_portal_base_url() -> str:
    from hermes_cli.auth import _nous_portal_base_url

    return _nous_portal_base_url({})


def _nonblank(value: Any) -> bool:
    return isinstance(value, str) and bool(value.strip())
