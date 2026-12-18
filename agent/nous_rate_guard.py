"""Cross-session rate limit guard for Nous Portal.

Writes rate limit state to a shared file so all sessions (CLI, gateway, cron,
auxiliary) can check whether Nous Portal is currently rate-limited before making
requests. Without it each 429 fans out into up to 9 calls per turn (3 SDK
retries x 3 Hermes retries), all counted against RPH.
"""

from __future__ import annotations

import contextlib
import json
import logging
import os
import time
from dataclasses import dataclass
from typing import Any, Mapping, Optional
from utils import atomic_write_text
from agent.plan_limits import cached_pricing, is_free
from agent.retry_utils import parse_retry_after_seconds
from agent.rate_limit_tracker import (
    _BUCKET_TAGS, _fmt_seconds, _safe_float, _safe_int, has_rate_limit_headers, lower_headers,
)
from hermes_cli.auth_constants import _decode_jwt_claims

logger = logging.getLogger(__name__)

# Reset windows shorter than this are transient upstream jitter, not a quota
# exhaustion worth a cross-session breaker trip.
_MIN_RESET_FOR_BREAKER_SECONDS = 60.0
format_remaining = _fmt_seconds


def _state_path() -> str:
    """Path to the Nous rate limit state file."""
    try:
        from hermes_constants import get_hermes_home
        base = get_hermes_home()
    except ImportError:
        base = os.path.join(os.path.expanduser("~"), ".hermes")
    return os.path.join(base, "rate_limits", "nous.json")


@dataclass(frozen=True)
class NousCooldown:
    reset_at: float
    org_id: Optional[str] = None
    billing_url: Optional[str] = None

    def free_plan_fields(self, agent: Any) -> dict:
        if not self.org_id or _request_org(agent) != self.org_id or not _free_model(agent):
            return {}
        return {"free_plan_limit": {"org_id": self.org_id, "billing_url": self.billing_url},
                "failure_resets_at": self.reset_at}


def _request_org(agent: Any) -> Optional[str]:
    key = getattr(agent, "api_key", None)
    claims = _decode_jwt_claims(key)
    if not claims.get("sub"):
        return None
    org = claims.get("org_id")
    if not org:
        # Older invoke tokens omit the org. Only the same stored login may supply it.
        from hermes_cli.auth import _load_auth_store, _load_provider_state

        with contextlib.suppress(Exception):
            state = _load_provider_state(_load_auth_store(), "nous") or {}
            if state.get("access_token") == key:
                org = state.get("org_id")
    return org if isinstance(org, str) and org else None


def _free_model(agent: Any) -> bool:
    model = getattr(agent, "model", "") or ""
    return model.endswith(":free") or is_free(model, cached_pricing())


def _parse_reset_seconds(headers: Optional[Mapping[str, str]]) -> Optional[float]:
    """Best reset estimate from hourly, per-minute, then retry-after headers."""
    lowered = lower_headers(headers)
    for key in ("x-ratelimit-reset-requests-1h", "x-ratelimit-reset-requests"):
        val = _safe_float(lowered.get(key), 0.0)
        if val > 0:
            return val
    return parse_retry_after_seconds(lowered.get("retry-after")) or None


def record_nous_rate_limit(
    *, headers: Optional[Mapping[str, str]] = None, error_context: Optional[dict[str, Any]] = None,
    default_cooldown: float = 300.0,
    free_plan: Optional[dict] = None,
) -> None:
    """Record that Nous Portal is rate-limited in the shared state file.

    Reset time comes from ``error_context["reset_at"]`` (the 429 body's own wait), then headers, then
    ``default_cooldown``. The body can name a retry time independent of the hourly bucket window.
    """
    now = time.time()
    reset_at = None
    if isinstance(error_context, dict):
        ctx_reset = error_context.get("reset_at")
        if isinstance(ctx_reset, (int, float)) and ctx_reset > now:
            reset_at = float(ctx_reset)
    if reset_at is None and (delay := _parse_reset_seconds(headers)) is not None:
        reset_at = now + delay
    if reset_at is None:
        reset_at = now + default_cooldown

    state = {"reset_at": reset_at, "recorded_at": now, "reset_seconds": reset_at - now, **(free_plan or {})}
    try:
        atomic_write_text(_state_path(), json.dumps(state))
        logger.info("Nous rate limit recorded: resets in %.0fs (at %.0f)", reset_at - now, reset_at)
    except Exception as exc:
        logger.debug("Failed to write Nous rate limit state: %s", exc)


def active_nous_cooldown() -> Optional[NousCooldown]:
    """Active cooldown; old files have no plan attribution and retain plain rate-limit recovery."""
    path = _state_path()
    try:
        with open(path, encoding="utf-8-sig") as f:
            state = json.load(f)
        if not isinstance(state, dict):
            return None
        remaining = state.get("reset_at", 0) - time.time()
        if remaining > 0:
            return NousCooldown(state["reset_at"], state.get("org_id"), state.get("billing_url"))
        with contextlib.suppress(OSError):
            os.unlink(path)
        return None
    except (OSError, json.JSONDecodeError, TypeError):
        return None


def nous_rate_limit_remaining() -> Optional[float]:
    cooldown = active_nous_cooldown()
    return cooldown.reset_at - time.time() if cooldown else None


def clear_upgraded_free_plan_limit(org_id: str) -> None:
    cooldown = active_nous_cooldown()
    if cooldown and cooldown.org_id == org_id:
        clear_nous_rate_limit()


def clear_nous_rate_limit() -> None:
    """Clear the rate limit state (e.g., after a successful Nous request)."""
    try:
        os.unlink(_state_path())
    except FileNotFoundError:
        pass
    except OSError as exc:
        logger.debug("Failed to clear Nous rate limit state: %s", exc)


def _is_exhausted(remaining: Optional[int], reset: Optional[float]) -> bool:
    """remaining == 0 AND a reset window long enough to be a real quota exhaustion."""
    return (
        remaining is not None
        and remaining <= 0
        and reset is not None
        and reset >= _MIN_RESET_FOR_BREAKER_SECONDS
    )


def is_genuine_nous_rate_limit(
    *, headers: Optional[Mapping[str, str]] = None, last_known_state: Optional[Any] = None,
) -> bool:
    """Decide whether a 429 from Nous Portal is a real account rate limit.

    Nous multiplexes upstream providers behind one key, so a 429 may be one
    upstream model out of capacity (clears in seconds) rather than our quota;
    tripping the breaker on that would block every Nous model for minutes.
    Only an exhausted bucket (remaining == 0 with reset >= 60s) in the 429's
    own headers, or in the last-known-good ``RateLimitState``, is genuine.
    """
    if _has_exhausted_bucket(_parse_buckets_from_headers(headers)):
        return True
    return last_known_state is not None and _has_exhausted_bucket_in_object(last_known_state)


def _parse_buckets_from_headers(
    headers: Optional[Mapping[str, str]],
) -> dict[str, tuple[Optional[int], Optional[float]]]:
    """(remaining, reset_seconds) per bucket from x-ratelimit-* headers ({} if none)."""
    lowered = lower_headers(headers)
    if not has_rate_limit_headers(lowered):
        return {}
    result: dict[str, tuple[Optional[int], Optional[float]]] = {}
    for _attr, tag in _BUCKET_TAGS:
        remaining = _safe_int(lowered.get(f"x-ratelimit-remaining-{tag}"), None)
        reset = _safe_float(lowered.get(f"x-ratelimit-reset-{tag}"), None)
        if remaining is not None or reset is not None:
            result[tag] = (remaining, reset)
    return result


def _has_exhausted_bucket(buckets: Mapping[str, tuple[Optional[int], Optional[float]]]) -> bool:
    return any(_is_exhausted(remaining, reset) for remaining, reset in buckets.values())


def _has_exhausted_bucket_in_object(state: Any) -> bool:
    """Check a RateLimitState-like object (duck-typed; missing attrs are skipped)."""
    for attr, _tag in _BUCKET_TAGS:
        bucket = getattr(state, attr, None)
        if bucket is None or (getattr(bucket, "limit", 0) or 0) <= 0:
            continue
        remaining = getattr(bucket, "remaining", 0) or 0
        reset = getattr(bucket, "remaining_seconds_now", None)
        if reset is None:
            reset = getattr(bucket, "reset_seconds", 0.0) or 0.0
        if _is_exhausted(remaining, reset):
            return True
    return False
