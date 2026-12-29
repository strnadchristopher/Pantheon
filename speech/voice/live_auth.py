"""Billing selection and redacted vendor errors for live voice."""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import Any, Callable, Optional, TypeVar

from agent.secret_scope import current_secret_scope

AUTH_AUTO = "auto"
AUTH_SUBSCRIPTION = "subscription"
AUTH_API_KEY = "api_key"
AUTH_MODES = (AUTH_AUTO, AUTH_SUBSCRIPTION, AUTH_API_KEY)

KIND_SUBSCRIPTION = "subscription"
KIND_API_KEY = "api_key"

# Where Desktop edits a vendor key; the env name in the message serves the CLI.
KEYS_PAGE = "Settings → Providers → API keys"
_KEY_WORDS = re.compile(r"api[ _-]?key", re.IGNORECASE)
# Region and spending-limit refusals also use 403. Offer key remediation for key/scope errors.
_KEY_OR_SCOPE_WORDS = re.compile(r"api[ _-]?key|permission|scope", re.IGNORECASE)

# A call bills exactly the one credential it disclosed (``open_selected``): it never moves on.
_ORDER = {
    AUTH_AUTO: (KIND_SUBSCRIPTION, KIND_API_KEY),
    AUTH_SUBSCRIPTION: (KIND_SUBSCRIPTION,),
    AUTH_API_KEY: (KIND_API_KEY,),
}


@dataclass(frozen=True)
class LiveCredential:
    bearer: str = field(repr=False)
    base_url: str
    kind: str  # KIND_SUBSCRIPTION | KIND_API_KEY
    source: str  # what status shows ("ChatGPT subscription", "xAI API key"); never the credential
    key_name: str = ""  # where a refused API key is replaced: the env var it came from or its voice.* path


@dataclass(frozen=True)
class EngineAccess:
    """How an engine's two credential kinds are named to the user."""

    engine: str  # "GPT-Live"
    account: str  # the sign-in: "ChatGPT", "your xAI account (SuperGrok / X Premium+)"
    vendor: str  # whose API key: "OpenAI"
    config_key: str  # "voice.gpt_live.auth"
    sign_in: str  # the CLI sign-in: "pantheon auth add openai-codex"


class VendorRefusal(Exception):
    """Private HTTP status and bounded body for categorizing a refusal."""

    def __init__(self, status: int, detail: str = ""):
        super().__init__(status)
        self.status = status
        self.detail = detail


class LiveAllowance(RuntimeError):
    """The selected voice credential has no remaining allowance."""


class LiveOriginError(ValueError):
    """A voice credential was configured for an unrecognized endpoint."""


def auth_preference(section: dict[str, Any]) -> str:
    """``voice.<engine>.auth``; unset or unknown means ``auto``."""
    raw = str(section.get("auth") or "").strip().lower().replace("-", "_")
    return raw if raw in AUTH_MODES else AUTH_AUTO


def kinds(preference: str) -> tuple[str, ...]:
    """The credential kinds ``preference`` allows, in order."""
    return _ORDER[preference]


def next_kind(preference: str, subscription: Optional[LiveCredential],
              api_key: Optional[LiveCredential]) -> Optional[str]:
    """The credential kind the next call starts on under ``preference`` (subscription first), or None."""
    candidates = ordered(preference, subscription, api_key)
    return candidates[0].kind if candidates else None


class BillingChoice(ValueError):
    """A native call asked to bill a credential kind the engine's ``voice.<engine>.auth`` excludes."""


def require_billing(access: EngineAccess, preference: str, kind: str) -> None:
    """A native call bills exactly the kind its consent named; the profile's choice may exclude it."""
    if kind not in _ORDER[preference]:
        raise BillingChoice(f"{access.engine} is set to {preference.replace('_', ' ')} in {access.config_key}")


def ordered(preference: str, subscription: Optional[LiveCredential], api_key: Optional[LiveCredential]) -> list[LiveCredential]:
    """The credentials to try, in ``preference`` order, skipping the ones that do not exist."""
    by_kind = {KIND_SUBSCRIPTION: subscription, KIND_API_KEY: api_key}
    return [cred for kind in _ORDER[preference] if (cred := by_kind[kind]) and cred.bearer]


def access_status(access: EngineAccess, preference: str, subscription: Optional[LiveCredential],
                  api_key: Optional[LiveCredential], missing_reason: str) -> dict[str, Any]:
    """The non-secret status fields every engine reports: the preference, which credentials exist,
    the one the next call starts on, and why none can when none can."""
    candidates = ordered(preference, subscription, api_key)
    has_sub = bool(subscription and subscription.bearer)
    has_key = bool(api_key and api_key.bearer)
    if candidates:
        reason = None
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
        "credentials": {"subscription": has_sub, "api_key": has_key},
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


def open_selected(access: EngineAccess, cred: LiveCredential, attempt: Callable[[LiveCredential], T]) -> T:
    """Run one attempt on the chosen billing source and expose a fixed failure message."""
    try:
        return attempt(cred)
    except VendorRefusal as exc:
        if exc.status == 429:
            raise LiveAllowance(f"{access.engine}: the selected account's voice allowance is exhausted.") from None
        if cred.kind == KIND_API_KEY and rejects_key(exc.status, exc.detail):
            raise KeyRejected(access.engine, access.vendor, exc.status, cred.key_name) from None
        raise RuntimeError(f"{access.engine} session was refused (HTTP {exc.status}).") from None
    except OSError:
        raise RuntimeError(f"Could not reach {access.engine}.") from None
