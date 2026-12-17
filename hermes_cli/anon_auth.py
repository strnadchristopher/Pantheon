"""Read legacy welcome-route metadata from saved configuration and provider responses."""

from __future__ import annotations

import logging
import math
import os
import time
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone, UTC
from pathlib import Path
from typing import Any, Callable, Dict, Optional

from agent.retry_utils import parse_retry_after_seconds
from hermes_cli.auth_constants import (
    AuthError, DEFAULT_NOUS_PORTAL_URL, DEFAULT_NOUS_WELCOME_URL, NOUS_INFERENCE_INVOKE_SCOPE, WELCOME_CLAIM_FLAG,
    _decode_jwt_claims, httpx)
from hermes_constants import profile_cli_selector

logger = logging.getLogger("hermes_cli.auth")

ANON_AUTH_METHOD = "anonymous"
ANON_CLIENT_ID = "nas-anonymous"
ANON_ACCOUNT_TIER = "anonymous"
GUEST_MODEL = "nous/welcome"
ANON_SECRET_HEADER = "x-anonymous-api-secret"
# The shared secret gates the anonymous surface during its integration phase. It is a deployment
# secret (Sid's), read from the environment only.
ANON_SECRET_ENV = "HERMES_ANON_API_SECRET"
# Preview cohort for the free tier's connector set, sent once on account creation so the account
# service can record it on the account. "1" / "true" send true and "0" / "false" send false; anything
# else (unset included) omits the field and the service applies its default. Self-reported and
# baked into desktop bundles in plain text: the service must treat it as a preference, never proof.
PREVIEW_FULL_CONNECTORS_ENV = "HERMES_PREVIEW_FULL_CONNECTORS"
GUEST_MINT_TIMEOUT_SECONDS = 5.0
# Copy shared by every surface that names the free tier (R-USR-1): never guest / anonymous / account.
FREE_TIER_LABEL = "Nous · free tier"
UPGRADE_HINT = "Run `hermes auth upgrade` to sign in with a Nous account, or /login inside a chat."
FREE_TIER_NOT_SIGNED_IN = (
    "You're not signed in. Free inference and connectors are always on. "
    "Run `hermes auth` to sign in with a Nous account.")


class AnonCredentialDead(AuthError):
    """NAS no longer knows this ``anon_`` credential (reaped, or claimed into a real account).

    The one client rule for reap AND claim: mark dead, re-mint on the next need.
    """


def _anon_err(message: str, code: str, *, retry_after: Optional[float] = None) -> AuthError:
    """An ``AuthError`` for a free-tier failure *code*; terminal-ness is the code's (``ANON_TERMINAL_CODES``)."""
    return AuthError(message, code=code, retry_after=retry_after, retryable=code not in ANON_TERMINAL_CODES)


# --- Free-tier failure codes ------------------------------------------------------------------------
#
# Every way the account service (NAS) or the wire can refuse the free tier, as one ``AuthError.code``
# each. Surfaces key their copy on the code; the message on the error is the surface-agnostic
# fallback (no ``/login``, no ``hermes`` verb, no guest / anonymous / credential). ``retryable``
# says whether a later attempt can succeed at all; ``retry_after`` is the wait the server named.
#
# What NAS actually sends (nous-account-service ``api/anonymous/gate.ts`` and the routes behind it):
#   404 ``not_found``             the surface is not enabled on this deployment (terminal)
#   503 ``temporarily_disabled``  the ops breaker is tripped (transient, no hint)
#   429 ``temporarily_unavailable`` + Retry-After   per-address / per-credential limits
#   428 ``pow_required`` / ``pow_invalid`` / ``pow_replayed``   proof-of-work enforced (not implemented here)
#   428 ``challenge_required`` + ``challenges[]``   a browser challenge first (``anon_challenge``)
#   403 ``signin_required`` / ``access_denied``     this client is refused without an account
#   404 ``unknown_token``         the credential was reaped or claimed (re-mint)
#   403 ``account_locked``        the account is locked (dead; never re-mint from it)
#   401                           an outstanding JWT whose account is gone (re-mint)
ANON_GATE_CLOSED = "anon_gate_closed"          # not enabled here: sign in, or another provider
ANON_GATE_PAUSED = "anon_gate_paused"          # ops breaker: keep checking in the background
ANON_RATE_LIMITED = "anon_rate_limited"        # too many sign-ups / exchanges: wait Retry-After
ANON_POW_REQUIRED = "anon_pow_required"        # proof of work requested: deferred, sign in instead
ANON_ACCOUNT_LOCKED = "anon_account_locked"    # dead, and no replacement is minted from it
ANON_CREDENTIAL_DEAD = "anon_credential_dead"  # reaped or claimed: replaced silently, once
ANON_UNREACHABLE = "anon_unreachable"          # timeout, DNS, refused connection
ANON_SERVER_ERROR = "anon_server_error"        # 5xx, non-JSON, malformed success body
ANON_CHALLENGE_REQUIRED = "anon_challenge_required"  # a browser check is still pending (``anon_challenge``)
ANON_SIGNIN_REQUIRED = "anon_signin_required"  # refused without an account, or a 428 this version can't run
# Codes a later attempt cannot fix (for this process / this version).
ANON_TERMINAL_CODES = frozenset({
    ANON_GATE_CLOSED, ANON_POW_REQUIRED, ANON_ACCOUNT_LOCKED, ANON_SIGNIN_REQUIRED})
# Codes that mean the account service itself is not answering: a sign-in (which goes through the
# same service) cannot help either, so surfaces offer "try again" / "another provider" only.
ANON_UNREACHABLE_CODES = frozenset({ANON_UNREACHABLE, ANON_SERVER_ERROR})

# Copy per code: what happened, then the one honest way forward. The free MODEL is never "off":
# what is unavailable is using Hermes without signing in, and signing in is free.
_SIGNIN_IS_FREE = "Signing in is free."
ANON_FAILURE_COPY = {
    ANON_GATE_CLOSED: f"This version can't be used without a Nous account. {_SIGNIN_IS_FREE}",
    ANON_GATE_PAUSED: f"Using Hermes without signing in is paused for a moment. {_SIGNIN_IS_FREE}",
    ANON_RATE_LIMITED: "Lots of people are getting started right now. Try again in {wait}. "
                       "Signing in is free and skips the wait.",
    ANON_POW_REQUIRED: "The Nous server asked for a proof of work, but that isn't implemented in your "
                       "Agent yet. Sign in with a Nous account to continue.",
    ANON_CHALLENGE_REQUIRED: "Finish the quick check in your browser, then try again.",
    ANON_SIGNIN_REQUIRED: "Free guest access isn't available here. Sign in with a Nous account to continue.",
    ANON_ACCOUNT_LOCKED: f"This session can't continue without signing in. {_SIGNIN_IS_FREE}",
    ANON_CREDENTIAL_DEAD: "Your session ended. A new one starts on its own.",
    ANON_UNREACHABLE: "The Nous service couldn't be reached. Check your internet connection and try again.",
    ANON_SERVER_ERROR: "The Nous service had a hiccup. Try again in a moment.",
}


def friendly_wait(seconds: Any) -> str:
    """A rounded, spoken duration for user copy: "a few seconds", "about a minute", "about 5 minutes",
    "about an hour". Never a raw second count."""
    try:
        s = max(0.0, float(seconds or 0))
    except (TypeError, ValueError):
        s = 0.0
    if s <= 15:
        return "a few seconds"
    if s < 90:
        return "about a minute"
    if s < 3600:
        return f"about {round(s / 60)} minutes"
    hours = round(s / 3600)
    return "about an hour" if hours <= 1 else f"about {hours} hours"


def anon_failure_copy(code: str, *, retry_after: Any = None) -> str:
    """The surface-agnostic sentence for a free-tier failure *code* (``ANON_FAILURE_COPY``)."""
    template = ANON_FAILURE_COPY.get(code) or ANON_FAILURE_COPY[ANON_SERVER_ERROR]
    return template.format(wait=friendly_wait(retry_after if retry_after else 60))


def guest_allowed() -> bool:
    """``nous.guest`` (default True) has not switched guests off: no connector guest, no trial."""
    from hermes_cli.auth_nous import nous_distribution_policy

    if not nous_distribution_policy().allow_guests:
        return False
    try:
        from hermes_cli.config import load_config_readonly
        nous_cfg = load_config_readonly().get("nous")
    except Exception:  # config unreadable: keep today's behaviour (no guest) rather than mint
        logger.debug("guest: config unreadable, treating nous.guest as false", exc_info=True)
        return False
    if not isinstance(nous_cfg, dict):
        return True
    return bool(nous_cfg.get("guest", True))


def is_guest_state(state: Any) -> bool:
    return isinstance(state, dict) and state.get("auth_method") == ANON_AUTH_METHOD


def is_anonymous_request(provider: Any, api_key: Any) -> bool:
    """Select anonymous error UX from the credential actually sent, never the saved profile or URL.

    This is display/recovery metadata, not token verification; the gateway authenticates the JWT.
    Named free accounts and opaque API keys must retain normal provider errors.
    """
    return provider == "nous" and _decode_jwt_claims(api_key).get("account_tier") == ANON_ACCOUNT_TIER


def is_anonymous_agent(agent: Any) -> bool:
    """:func:`is_anonymous_request` for a live agent: read at call time, since the credential rotates."""
    return is_anonymous_request(getattr(agent, "provider", ""), getattr(agent, "api_key", None))


def current_nous_state() -> Optional[dict[str, Any]]:
    """The profile's ``providers.nous`` state without locking or network (status/picker reads)."""
    from hermes_cli.auth import _load_auth_store, _load_provider_state
    try:
        return _load_provider_state(_load_auth_store(), "nous")
    except Exception as exc:
        logger.debug("guest: auth store unreadable: %s", exc)
        return None


def has_guest() -> bool:
    return is_guest_state(current_nous_state())


def on_local_desktop_backend() -> bool:
    """This activity is work for the Desktop app on this machine: a request from, or a turn of a chat
    created by, a connection ``process_identity.local_desktop_client`` accepted. Never an SSH, URL or
    cloud backend, a shell the desktop launched, or the gateway's other clients."""
    from hermes_cli.process_identity import serves_local_desktop_now
    return serves_local_desktop_now()


def free_inference_active(state: Any = None) -> bool:
    """The welcome trial carries inference: a guest that claimed it and guests
    still allowed. Only the claim is the local Desktop's (``welcome_trial``); once claimed, every
    surface of the install runs on it. *state* defaults to the profile's."""
    state = current_nous_state() if state is None else state
    return is_guest_state(state) and state.get(WELCOME_CLAIM_FLAG) is True and guest_allowed()


def own_trial_active(profile_only: bool = False) -> bool:
    """:func:`free_inference_active` for readiness checks. ``profile_only`` reads this profile's own
    auth.json only: a named profile must not look ready on the default profile's trial
    (``current_nous_state`` falls back to the root store)."""
    if not profile_only:
        return free_inference_active()
    from hermes_cli.auth import _load_auth_store, _provider_state_in
    try:
        return free_inference_active(_provider_state_in(_load_auth_store(), "nous") or {})
    except OSError:  # unreadable store: ``_load_auth_store`` already logged it
        return False


def trial_model() -> str:
    """The last rung of model resolution, below every model the user named (``model.default``, a cron
    or task pin): ``nous/welcome`` while the welcome trial carries inference, else ''. Never written to
    config.yaml, so it stops applying the moment the user configures a real model."""
    return GUEST_MODEL if free_inference_active() else ""


def has_free_tier_account() -> bool:
    """True when the profile's Nous identity is a guest that carries inference here.

    Profile-level: use for status, picker and notice surfaces. Routing decisions (which model a
    request may carry) must use :func:`route_is_welcome_host` on the SELECTED runtime instead: a
    credential-pool entry can pick a paid Nous key while the profile singleton is still a guest.
    """
    return free_inference_active()


def guest_without_free_tier(state: Any) -> bool:
    """A guest that does not carry inference here: it serves connectors and managed tools only, so
    inference, account and status readers treat the profile as not signed in."""
    return is_guest_state(state) and not free_inference_active(state)


def free_tier_route() -> bool:
    from hermes_cli.auth import resolve_provider
    return has_free_tier_account() and resolve_provider("auto") == "nous"


WELCOME_HOSTS = frozenset({"welcome-api.nousresearch.com"})
# Dev-only: extra hostnames that count as the welcome host, comma-separated (for example
# ``127.0.0.1`` while ``NOUS_INFERENCE_BASE_URL`` points at a local stand-in). Read from the
# environment, which the user controls, so it sits at the same trust level as the URL override
# itself; it never widens the NETWORK-side allowlist in ``auth_nous``.
EXTRA_WELCOME_HOSTS_ENV = "HERMES_EXTRA_WELCOME_HOSTS"


def welcome_hosts() -> frozenset[str]:
    """``WELCOME_HOSTS`` plus any ``HERMES_EXTRA_WELCOME_HOSTS`` entries (lowercased hostnames)."""
    raw = os.environ.get(EXTRA_WELCOME_HOSTS_ENV) or ""
    extra = {part.strip().lower() for part in raw.split(",") if part.strip()}
    return WELCOME_HOSTS | frozenset(extra) if extra else WELCOME_HOSTS


def pin_model_for_route(provider: Any, base_url: Any, model: Any) -> Any:
    """Model policy at agent START: on the Nous welcome host the model is ``nous/welcome``; anywhere
    else the caller's model stands. Used once, when the route is first finalized. Mid-conversation
    route changes go through :func:`route_can_serve_model` instead: a conversation's model is never
    silently rewritten by a credential rotation.
    """
    if provider == "nous" and route_is_welcome_host(base_url):
        if model and model != GUEST_MODEL:
            logger.info("Nous free tier: using %s instead of configured model %s", GUEST_MODEL, model)
        return GUEST_MODEL
    return model


def route_can_serve_model(provider: Any, base_url: Any, model: Any) -> bool:
    """Eligibility for a credential ROTATION: the welcome host serves only ``nous/welcome``, so a
    conversation on any other model must not be rotated onto it (and a ``nous/welcome`` conversation
    may move to the portal host, which serves it too). Non-Nous routes are always eligible."""
    if provider != "nous" or not route_is_welcome_host(base_url):
        return True
    return not model or model == GUEST_MODEL


def route_is_welcome_host(base_url: Any) -> bool:
    """The routing predicate for the free tier: the welcome host serves exactly ``nous/welcome``.

    Keyed on the resolved endpoint, never on profile state, so a paid pool credential routed to the
    portal host keeps its model even when a guest singleton exists beside it.
    """
    from urllib.parse import urlparse
    try:
        host = (urlparse(str(base_url or "")).hostname or "").lower()
    except ValueError:
        return False
    return host in welcome_hosts()


def held_connectors_token(state: Any, *, skew_seconds: Optional[int] = None) -> Optional[str]:
    """The bearer a connectors / managed-tools call sends: the profile's token (for a guest the
    inference one, a superset), else a guest's connectors-only token, preferring one that outlives
    *skew_seconds*. ``None`` also accepts an expiring token (availability probes)."""
    from hermes_cli.auth import _is_expiring
    if not isinstance(state, dict):
        return None
    slots = (state, state.get("connectors_token") if is_guest_state(state) else None)
    held = [(s["access_token"], s.get("expires_at")) for s in slots
            if isinstance(s, dict) and isinstance(s.get("access_token"), str) and s["access_token"]]
    live = next((token for token, exp in held if not _is_expiring(exp, skew_seconds or 0)), None)
    return live or (held[0][0] if held and skew_seconds is None else None)


def on_free_model(agent: Any, base_url: Any) -> bool:
    """The request went to the free tier's host on a free-tier credential."""
    return route_is_welcome_host(base_url) and is_anonymous_agent(agent)


# --- Gateway welcome-tier contract: structured refusals and the model-switch header ------------------
#
# The inference gateway answers a welcome-tier request it will not serve with a structured 429
# (``{status, message, reason, retry_after, alternates?, upgrade_url?}``), and a request on the wrong
# host with a 400 (or a 403 while the tier is dark) whose message names the right host. A NAMED
# account that still asks for ``nous/welcome`` is served the id's backing model and told what to
# switch to in the ``x-nous-model-switch`` response header. Every rule for reading those lives here;
# the error classifier and the turn loop only call in.

MODEL_SWITCH_HEADER = "x-nous-model-switch"
# Fairshare refusal reasons the welcome tier can answer with (api ``FairshareRefusalReason``).
WELCOME_REFUSAL_REASONS = frozenset(
    {"model_not_free", "feature_not_free", "at_capacity", "admission_closed", "rate_limited"})
# Reasons that mean "not on this tier, ever": no retry helps, only a sign-in or another provider.
WELCOME_TIER_GATE_REASONS = frozenset({"model_not_free", "feature_not_free"})
# Gateway messages (lowercased substrings) for a request on the wrong host or a dark tier.
_WELCOME_ROUTE_REFUSALS = (
    ("anonymous accounts must use", "anon_on_paid_host"),
    ("serves anonymous hermes agent accounts only", "named_on_welcome_host"),
    ("anonymous accounts are not accepted", "tier_disabled"),
    # The gateway's answer to an expired or unreadable bearer: the credential, not the tier. A
    # retry that waited out a long rate limit outlives the 15-minute free-tier JWT and lands here.
    ("invalid jwt", "session_expired"),
)
_WELCOME_ROUTE_COPY = {
    # Only reachable when the route heal (``turn_recovery._recover_welcome_tier``) could not move
    # the session: the one cause left is a user-set NOUS_INFERENCE_BASE_URL naming the paid host.
    "anon_on_paid_host": "This install is set to use a different Nous server (NOUS_INFERENCE_BASE_URL). "
                         "Unset it to use the free model, or sign in. {signin}",
    "named_on_welcome_host": "This Nous account needs to reconnect. {model_hint}",
    "tier_disabled": "Using Hermes without signing in is switched off right now. "
                     "Sign in to keep chatting, it's free. {signin}",
    # Only reachable when re-exchanging the free credential failed (``turn_recovery._recover_welcome_tier``).
    "session_expired": "Hermes couldn't renew its connection to the free model. "
                       "Send your message again, or sign in to keep chatting, it's free. {signin}",
}
# The sign-in door, phrased for a chat surface (slash command) and for a terminal.
_SIGNIN_CHAT = "Select a provider with /model."
# Terminal commands name the failing profile: another terminal's bare `hermes` follows the sticky
# profile, so setup there would leave this chat blocked.
def _signin_terminal() -> str:
    return free_tier_provider_door()
_MODEL_HINT_CHAT = "Run /model and pick the Nous row again."
_MODEL_HINT_TERMINAL = "Run `hermes model` and pick the Nous row again."
# Terminal copy for a free-model outage once the retries are spent (5xx, transport failure).
FREE_TIER_OUTAGE_COPY = ("The free model is having trouble responding right now. "
                         "Try sending your message again in a minute.")


def parse_welcome_refusal(body: Any) -> Optional[dict[str, Any]]:
    """The structured welcome-tier refusal in a gateway 429 body, or None for any other shape.

    Returns ``{"reason", "retry_after", "alternates", "upgrade_url"}`` with ``retry_after`` an int
    of whole seconds (0 when the gateway sent none) and ``alternates`` a list of model ids.
    """
    if not isinstance(body, dict):
        return None
    reason = body.get("reason")
    if not isinstance(reason, str) or reason not in WELCOME_REFUSAL_REASONS:
        return None
    raw_retry = body.get("retry_after")
    try:
        retry_after = max(0, int(float(raw_retry))) if raw_retry not in (None, "") else 0
    except (TypeError, ValueError):
        retry_after = 0
    raw_alternates = body.get("alternates")
    alternates = [str(a) for a in raw_alternates if isinstance(a, str) and a] if isinstance(raw_alternates, list) else []
    upgrade_url = body.get("upgrade_url")
    return {"reason": reason, "retry_after": retry_after, "alternates": alternates,
            "upgrade_url": upgrade_url if isinstance(upgrade_url, str) else ""}


def welcome_refusal_copy(refusal: dict[str, Any], *, model: str = "", in_chat: bool = True, door: bool = True) -> str:
    """User copy for a structured welcome-tier refusal: what happened and the one way forward.

    Never guest / anonymous / claim; ``in_chat`` picks ``/login`` over the terminal verb.
    ``door=False`` leaves the "To sign in: …" tail off, for a surface that renders the sign-in as
    a button beside the sentence (the desktop's error card)."""
    signin = (_SIGNIN_CHAT if in_chat else _signin_terminal()) if door else ""
    reason = str(refusal.get("reason") or "")
    alternates = refusal.get("alternates") or []
    serves = alternates[0] if alternates else GUEST_MODEL
    retry = int(refusal.get("retry_after") or 0)
    wait = friendly_wait(retry) if retry > 0 else "a little while"
    if reason == "model_not_free":
        what = f"{model} isn't" if model else "That model isn't"
        return (f"{what} available without signing in, so Hermes uses {serves} for now. "
                f"Sign in for more models. {signin}").rstrip()
    if reason == "feature_not_free":
        return f"That isn't available without signing in. Sign in to use it, it's free. {signin}".rstrip()
    if reason == "at_capacity":
        return ("Chatting without signing in is really busy right now. Sign in to skip the queue, "
                f"it's free, or try again in {wait}. {signin}").rstrip()
    if reason == "admission_closed":
        return ("Chatting without signing in is full right now. Sign in to keep going, "
                f"it's free, or try again in {wait}. {signin}").rstrip()
    if reason == "rate_limited":
        provider = free_tier_provider_door() if door else ""
        return " ".join(part for part in (FREE_TIER_RATE_LIMIT_CARD, provider, signin) if part)
    return f"Hermes couldn't send that without signing in. Signing in is free. {signin}".rstrip()


def welcome_route_refusal(status: Any, message: Any, base_url: Any = None) -> Optional[str]:
    """Which host cross-refusal a gateway 400/403 is; None for any other error.

    ``"anon_on_paid_host"``: a free-tier JWT reached the paid host. ``"named_on_welcome_host"``: an
    account or API key reached the free tier's host. ``"tier_disabled"``: the tier is dark
    (``WELCOME_MODE=off``). Each is deterministic for the request: retrying cannot help.
    ``"session_expired"``: the 403 names the bearer (``invalid jwt``); a fresh credential heals it.

    The dark-tier 403 is keyed on the ROUTE, not the message: the gateway's permission error
    carries only its generic sentence (the detail stays in its logs), so any 403 answered by the
    welcome host means the tier refused this install. The message needles remain for gateways
    that do spell it out, and for the two wrong-host 400s."""
    if status not in (400, 403):
        return None
    text = str(message or "").lower()
    kind = next((kind for needle, kind in _WELCOME_ROUTE_REFUSALS if needle in text), None)
    if kind is None and status == 403 and route_is_welcome_host(base_url):
        return "tier_disabled"
    return kind


def welcome_route_refusal_copy(kind: str, *, in_chat: bool = True, door: bool = True) -> str:
    template = _WELCOME_ROUTE_COPY.get(kind) or "Hermes couldn't reach the free model on this route."
    return template.format(
        host=DEFAULT_NOUS_WELCOME_URL, signin=(_SIGNIN_CHAT if in_chat else _signin_terminal()) if door else "",
        model_hint=_MODEL_HINT_CHAT if in_chat else _MODEL_HINT_TERMINAL).rstrip()


def note_model_switch(agent: Any, headers: Any) -> Optional[str]:
    """Record the gateway's ``x-nous-model-switch`` header on *agent* for the next call, if present.

    The header arrives on a NAMED account's response that asked for ``nous/welcome`` (the gateway
    served the backing model and billed it normally): the free tier's model no longer belongs in
    this install's configuration. Recorded here, applied by :func:`apply_model_switch` between
    calls so a response still streaming is never re-labelled under itself. Returns the backing id.
    """
    if headers is None:
        return None
    value = None
    try:
        value = headers.get(MODEL_SWITCH_HEADER)
        if value is None and hasattr(headers, "items"):
            value = next((v for k, v in headers.items() if str(k).lower() == MODEL_SWITCH_HEADER), None)
    except Exception:
        return None
    backing = str(value or "").strip()
    if not backing:
        return None
    requested = str(getattr(agent, "model", "") or "")
    if backing == requested:
        return None
    try:
        agent._nous_pending_model_switch = (requested, backing)
    except Exception:
        return None
    return backing


def apply_model_switch(agent: Any) -> Optional[str]:
    """Move *agent* (and the config default, when it still names the switched id) to the backing
    model the gateway named. Returns the new model, or None when nothing was pending.

    Runs once per recorded header, between calls. The conversation keeps its history; only the id
    the next request carries changes, so a promoted account stops relying on the gateway's reverse
    map. The config write is the same one a sign-in completion uses, so ``hermes model`` and the
    gateway's config re-read agree with the live session.
    """
    pending = getattr(agent, "_nous_pending_model_switch", None)
    if not pending:
        return None
    agent._nous_pending_model_switch = None
    requested, backing = pending
    if str(getattr(agent, "model", "") or "") != requested:
        return None  # the session already moved (a /model, a sign-in sweep)
    agent.model = backing
    # The gateway's cache check compares agent.model with the config default and evicts on a
    # mismatch it did not cause; this pair names the move so the check can recognise exactly this
    # server-driven switch even when the config write below did not land.
    agent._nous_model_switch = (requested, backing)
    logger.info("Nous gateway asked to switch %s -> %s; applied for this session", requested, backing)
    try:
        from hermes_cli.config import load_config_readonly
        raw = load_config_readonly().get("model")
        model_cfg = raw if isinstance(raw, dict) else ({"default": raw} if isinstance(raw, str) else {})
        if str(model_cfg.get("default") or "").strip() == requested:
            from hermes_cli.auth import _update_config_for_provider
            _update_config_for_provider(
                "nous", str(getattr(agent, "base_url", "") or ""), default_model=backing)
            logger.info("Config default model moved %s -> %s", requested, backing)
    except Exception as exc:
        logger.debug("model switch: config default left as is: %s", exc)
    status = getattr(agent, "_buffer_status", None)
    if callable(status):
        try:
            status(f"Model is now {backing} (your account's model; {requested} is the free tier's).")
        except Exception:
            pass
    return backing


# One-time CLI notice: an install whose inference is carried by an explicit provider learns once that
# the free tier (inference + connectors) now exists. The flag lives on the guest state itself so it
# dies with the identity; a fresh guest (re-mint, new profile) may announce itself once more.
GUEST_NOTICE_FLAG = "guest_notice_shown"


def guest_notice_pending() -> bool:
    """True when a guest identity exists and the one-time availability notice has not been shown."""
    state = current_nous_state()
    return free_inference_active(state) and not bool(state.get(GUEST_NOTICE_FLAG))


def mark_guest_notice_shown() -> bool:
    """Persist ``guest_notice_shown`` on the guest's ``providers.nous`` state (whichever store holds it).

    Returns True when a flag was written; False when there is no guest to mark."""
    return set_guest_flag(GUEST_NOTICE_FLAG) is not None


def set_guest_flag(flag: str) -> Optional[dict[str, Any]]:
    """Set *flag* on the guest's ``providers.nous`` state in whichever store holds it, and return the
    updated state; None when there is no guest."""
    from hermes_cli.auth import _provider_state_transaction
    with _provider_state_transaction("nous") as (auth_store, state, source_path):
        if not is_guest_state(state) or source_path is None:
            return None
        if state.get(flag):
            return state
        state = {**state, flag: True}
        _save_guest_state(auth_store, state, source_path)
    return state


def _save_guest_state(auth_store: dict[str, Any], state: dict[str, Any], source_path: Path) -> None:
    """Write the guest's ``providers.nous`` back to the store it was read from (the caller holds its lock)."""
    from hermes_cli.auth import _auth_file_path, _load_auth_store, _same_path, _save_auth_store, _store_section
    if _same_path(source_path, _auth_file_path()):
        _store_section(auth_store, "providers")["nous"] = state
        _save_auth_store(auth_store)
    else:
        source_store = _load_auth_store(source_path)
        _store_section(source_store, "providers")["nous"] = state
        _save_auth_store(source_store, target_path=source_path)


FREE_TIER_RATE_LIMIT_CARD = "The welcome trial has ended. Choose a configured provider to continue."


def free_tier_provider_door() -> str:
    return f"To select a provider, run `hermes {profile_cli_selector()}model`."


def free_tier_rate_limit_chat() -> str:
    return f"{FREE_TIER_RATE_LIMIT_CARD} {free_tier_provider_door()}"
