"""Billing selection and redacted vendor errors for live voice."""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import Any, Callable, Optional, TypeVar

from agent.secret_scope import current_secret_scope

AUTH_AUTO = "auto"
AUTH_SUBSCRIPTION = "subscription"
AUTH_API_KEY = "api_key"
# GPT-Live only: the user's Nous credits through the Nous tool gateway (upstream #169675).
AUTH_NOUS = "nous"
AUTH_MODES = (AUTH_AUTO, AUTH_SUBSCRIPTION, AUTH_API_KEY)
AUTH_MODES_WITH_NOUS = (*AUTH_MODES, AUTH_NOUS)

KIND_SUBSCRIPTION = "subscription"
KIND_API_KEY = "api_key"
KIND_NOUS = "nous"

# The Nous tool gateway's refusals: no credits left, an account without paid access, too many
# concurrent live sessions on the account, a login it does not accept.
NOUS_NO_CREDITS = 402
NOUS_NOT_ENTITLED = 403
NOUS_TOO_MANY = 429
NOUS_LOGIN_REFUSED = 401

# Where Desktop edits a vendor key; the env name in the message serves the CLI.
KEYS_PAGE = "Settings → Providers → API keys"
_KEY_WORDS = re.compile(r"api[ _-]?key", re.IGNORECASE)
# Region and spending-limit refusals also use 403. Offer key remediation for key/scope errors.
_KEY_OR_SCOPE_WORDS = re.compile(r"api[ _-]?key|permission|scope", re.IGNORECASE)

# Under auto the user's own credentials come first; a Nous account with paid access is last, so a
# Nous sign-in alone makes GPT-Live ready while plan and key users keep their own billing. A call
# still bills exactly the one credential it disclosed (``open_selected``): it never moves on.
_ORDER = {
    AUTH_AUTO: (KIND_SUBSCRIPTION, KIND_API_KEY, KIND_NOUS),
    AUTH_SUBSCRIPTION: (KIND_SUBSCRIPTION,),
    AUTH_API_KEY: (KIND_API_KEY,),
    AUTH_NOUS: (KIND_NOUS,),
}


@dataclass(frozen=True)
class LiveCredential:
    bearer: str = field(repr=False)
    base_url: str
    kind: str  # KIND_SUBSCRIPTION | KIND_API_KEY | KIND_NOUS
    source: str  # what status shows ("ChatGPT subscription", "xAI API key"); never the credential
    key_name: str = ""  # where a refused API key is replaced: the env var it came from or its voice.* path


@dataclass(frozen=True)
class EngineAccess:
    """How an engine's two credential kinds are named to the user."""

    engine: str  # "GPT-Live"
    account: str  # the sign-in: "ChatGPT", "your xAI account (SuperGrok / X Premium+)"
    vendor: str  # whose API key: "OpenAI"
    config_key: str  # "voice.gpt_live.auth"
    sign_in: str  # the CLI sign-in: "hermes auth add openai-codex"
    nous: bool = False  # a Nous tool gateway route serves this engine on the user's Nous credits


class VendorRefusal(Exception):
    """Private HTTP status and bounded body for categorizing a refusal."""

    def __init__(self, status: int, detail: str = ""):
        super().__init__(status)
        self.status = status
        self.detail = detail


class LiveAllowance(RuntimeError):
    """The selected voice credential has no remaining allowance."""


class NousRefused(RuntimeError):
    """The Nous tool gateway refused a live session (not entitled, too many calls, login refused)."""

    def __init__(self, message: str, status: int):
        super().__init__(message)
        self.status = status


class LiveOriginError(ValueError):
    """A voice credential was configured for an unrecognized endpoint."""


def auth_preference(section: dict[str, Any], modes: tuple[str, ...] = AUTH_MODES) -> str:
    """``voice.<engine>.auth`` among the engine's ``modes``; unset or unknown means ``auto``."""
    raw = str(section.get("auth") or "").strip().lower().replace("-", "_")
    return raw if raw in modes else AUTH_AUTO


def kinds(preference: str) -> tuple[str, ...]:
    """The credential kinds ``preference`` allows, in order."""
    return _ORDER[preference]


def next_kind(preference: str, subscription: Optional[LiveCredential],
              api_key: Optional[LiveCredential], nous: Optional[LiveCredential] = None) -> Optional[str]:
    """The credential kind the next call starts on under ``preference`` (subscription first), or None."""
    candidates = ordered(preference, subscription, api_key, nous)
    return candidates[0].kind if candidates else None


class BillingChoice(ValueError):
    """A native call asked to bill a credential kind the engine's ``voice.<engine>.auth`` excludes."""


def require_billing(access: "EngineAccess", preference: str, kind: str) -> None:
    """A native call bills exactly the kind its consent named; the profile's choice may exclude it."""
    if kind not in _ORDER[preference]:
        raise BillingChoice(f"{access.engine} is set to {preference.replace('_', ' ')} in {access.config_key}")


def ordered(preference: str, subscription: Optional[LiveCredential], api_key: Optional[LiveCredential],
            nous: Optional[LiveCredential] = None) -> list[LiveCredential]:
    """The credentials to try, in ``preference`` order, skipping the ones that do not exist."""
    by_kind = {KIND_SUBSCRIPTION: subscription, KIND_API_KEY: api_key, KIND_NOUS: nous}
    return [cred for kind in _ORDER[preference] if (cred := by_kind[kind]) and cred.bearer]


def access_status(access: EngineAccess, preference: str, subscription: Optional[LiveCredential],
                  api_key: Optional[LiveCredential], missing_reason: str,
                  nous: Optional[LiveCredential] = None) -> dict[str, Any]:
    """The non-secret status fields every engine reports: the preference, which credentials exist,
    the one the next call starts on, and why none can when none can. An engine with a Nous route
    also reports ``credentials.nous``."""
    candidates = ordered(preference, subscription, api_key, nous)
    has_sub = bool(subscription and subscription.bearer)
    has_key = bool(api_key and api_key.bearer)
    held = {"subscription": has_sub, "api_key": has_key}
    if access.nous:
        held["nous"] = bool(nous and nous.bearer)
    if candidates:
        reason = None
    elif preference == AUTH_NOUS:
        reason = (f"{access.engine} is set to use your Nous credits: sign in to a Nous account with paid "
                  f"access (hermes auth add nous), or set {access.config_key} to auto")
    elif preference == AUTH_SUBSCRIPTION:
        reason = (f"{access.engine} is set to use your {access.account} sign-in: sign in "
                  f"({access.sign_in})" + (f", or set {access.config_key} to api_key to use your {access.vendor} "
                                           "API key" if has_key else ""))
    elif preference == AUTH_API_KEY:
        reason = (f"{access.engine} is set to use an {access.vendor} API key: add one"
                  + (f", or set {access.config_key} to auto to use your {access.account} sign-in" if has_sub else ""))
    else:
        reason = missing_reason
    return {
        "available": bool(candidates),
        "reason": reason,
        "source": candidates[0].source if candidates else None,
        "auth": preference,
        "credentials": held,
    }


def scoped_sign_in_tokens(provider: str) -> set[str] | None:
    """OAuth grants in the bound profile's own store. General auth also supports root borrowing."""
    if current_secret_scope() is None:
        return None
    # The auth package imports voice credential helpers through its provider stack.
    from hermes_cli.auth import _load_auth_store, _provider_state_in

    store = _load_auth_store()
    state = _provider_state_in(store, provider) or {}
    singleton = state.get("tokens")
    pool = store.get("credential_pool")
    rows = pool.get(provider) if isinstance(pool, dict) else None
    entries = [singleton, *(rows if isinstance(rows, list) else [])]
    return {
        token.strip() for entry in entries
        if isinstance(entry, dict) and entry.get("last_status") != "dead"
        and isinstance(token := entry.get("access_token"), str) and token.strip()
    }


def rejects_key(status: int, body: str) -> bool:
    if status == 401:
        return True
    if status == 400:
        return bool(_KEY_WORDS.search(body))
    return status == 403 and bool(_KEY_OR_SCOPE_WORDS.search(body))


class KeyRejected(RuntimeError):
    """Credential remediation with a fixed message and a local settings key."""

    def __init__(self, engine: str, vendor: str, status: int, key: str):
        replacement = (f"Replace {key} in config.yaml." if key.startswith("voice.") else
                       f"Replace your {vendor} API key ({key}) in {KEYS_PAGE}.")
        super().__init__(f"{engine}: {vendor} rejected the API key (HTTP {status}). {replacement}")
        self.key = key


T = TypeVar("T")


def nous_refusal_message(access: EngineAccess, status: int) -> str:
    """The Nous tool gateway refused the session: why, in the user's words, and the way out."""
    what, way_out = {
        NOUS_NO_CREDITS: ("you are out of Nous credits", f"Top up your Nous account, or add an {access.vendor} API key"),
        NOUS_NOT_ENTITLED: ("live voice on Nous credits needs a paid Nous subscription or purchased credits",
                            f"Upgrade your Nous plan, or add an {access.vendor} API key"),
        NOUS_TOO_MANY: ("your Nous account has too many live calls open", "Hang up another live call and try again"),
        NOUS_LOGIN_REFUSED: ("Nous refused your login", "Sign in again (hermes auth add nous)"),
    }.get(status, ("the Nous tool gateway refused the call", "Try again in a moment"))
    return f"{access.engine}: {what} (HTTP {status}). {way_out}."


def open_selected(access: EngineAccess, cred: LiveCredential, attempt: Callable[[LiveCredential], T]) -> T:
    """Run one attempt on the chosen billing source and expose a fixed failure message."""
    try:
        return attempt(cred)
    except VendorRefusal as exc:
        if cred.kind == KIND_NOUS:
            message = nous_refusal_message(access, exc.status)
            if exc.status == NOUS_NO_CREDITS:
                raise LiveAllowance(message) from None
            raise NousRefused(message, exc.status) from None
        if exc.status == 429:
            raise LiveAllowance(f"{access.engine}: the selected account's voice allowance is exhausted.") from None
        if cred.kind == KIND_API_KEY and rejects_key(exc.status, exc.detail):
            raise KeyRejected(access.engine, access.vendor, exc.status, cred.key_name) from None
        raise RuntimeError(f"{access.engine} session was refused (HTTP {exc.status}).") from None
    except OSError:
        raise RuntimeError(f"Could not reach {access.engine}.") from None
