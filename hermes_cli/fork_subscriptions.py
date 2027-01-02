"""Noah subscription identities, quota summaries and pinned runtime resolution."""
from __future__ import annotations

import hashlib
import json
import math
import os
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from contextvars import copy_context
from dataclasses import asdict, dataclass
from datetime import datetime
from pathlib import Path
from threading import Event, Lock
from urllib.parse import urlsplit

import httpx

from agent.account_usage import _codex_snapshot_identity, _fetch_codex_account_usage_read_only
from agent.credential_pool_plugin import external_process_discovery_login
from agent.credential_sources import adopt_external_logins_enabled
from agent.memory_provider import spawn_context_thread
from agent.reasoning_effort import (
    DEEPSEEK_V4_EFFORTS, catalog_reasoning_efforts, codex_supported_efforts, explicit_route_efforts,
)
from hermes_cli.auth import resolve_api_key_provider_credentials
from hermes_cli.auth_codex import (
    _codex_access_token_is_expiring,
    _import_codex_cli_tokens,
    resolve_codex_catalog_credentials,
    resolve_codex_runtime_credentials,
)
from hermes_cli.auth_constants import AuthError
from hermes_cli.codex_models import (
    DEFAULT_CODEX_MODELS, _add_context_variants, _catalog_windows, _ranked_slugs, fetch_account_catalog, load_account_metadata,
)
from hermes_cli.models_catalog_static import CuratedFallbackModels
from hermes_constants import get_hermes_home
from hermes_platform.resolver import locate_command
from persistence.core.errors import AuthorityRefusal
from providers import get_provider_profile

CODEX = "openai"
# The first seat is the preferred (default) Claude subscription.
CLAUDE_SEATS = ("claude-max", "claude-1", "claude-2")
PRIMARY_SEAT = CLAUDE_SEATS[0]
ANTIGRAVITY = "antigravity-cli"
SWITCHBOARD = "fork-switchboard"
AUTO = "fork-auto"
OPENAI_ROUTE = "fork-openai"
# Pay-per-token API key (DEEPSEEK_API_KEY), not a subscription: a manual pick only. It has no quota
# row, so Auto and the usage-limit switch never spend it.
DEEPSEEK = "deepseek"
DEEPSEEK_ROUTE = "fork-deepseek"
DIRECTSDK = "claude-subscription-directsdk-experimental"
OPUS = "claude-opus-5-6"
SOL = "gpt-6.2-sol"
ROUTES = (*CLAUDE_SEATS, OPENAI_ROUTE, DEEPSEEK_ROUTE, SWITCHBOARD)
# Quota rows are listed in this order (Claude Max first).
LABELS = {PRIMARY_SEAT: "Claude Max", CODEX: "OpenAI", "claude-1": "Claude 1", "claude-2": "Claude 2",
          ANTIGRAVITY: "Antigravity CLI"}
SWITCHBOARD_HEADERS = {"X-Inference-Task": "hermes.chat"}
SWITCHBOARD_CONTROLS = "_switchboard_controls"
ARCHIE_ENGINES = frozenset(("bonsai", "ollama"))
SWITCHBOARD_EFFORTS = ("auto", "low", "medium", "high")
SWITCHBOARD_THINKING = ("auto", "off", "on")
SWITCHBOARD_MODES = ("switchboard-auto", "switchboard-on")
GEMINI_GROUP = "Gemini Models"
WINDOW_NAMES = {"5h": "five_hour", "weekly": "weekly"}
AGY_IDENTITY_NOTE = "Uses the active Antigravity CLI login. Hermes cannot verify the Google account."
TTL = 120
UNKNOWN = {"status": "unknown"}
UNSUPPORTED = {"status": "unsupported"}
_CACHE: dict[Path, tuple[Bindings, float, dict]] = {}
_REFRESHING: dict[Path, Event] = {}
_LOCK = Lock()


@dataclass(frozen=True)
class Seat:
    directory: Path
    identity_sha256: str


@dataclass(frozen=True)
class Bindings:
    enabled: bool
    openai_sha256: str
    claude: tuple[Seat | None, ...]
    antigravity: bool
    switchboard: str
    engines: tuple[str, ...]


class QuotaSummary(dict):
    """Quota payload with its owner binding available to the local Auto router."""

    def __init__(self, payload: dict, bound: Bindings) -> None:
        super().__init__(payload)
        self.bound = bound


class ClaudeBindingUnavailable(ValueError):
    """The bound CLI could not report its current identity."""


@dataclass(frozen=True)
class SwitchboardControls:
    effort: tuple[str, ...] = ("auto",)
    thinking: tuple[str, ...] = ("auto",)
    legacy_openai_controls: bool = False

    def request_body(self, reasoning: dict | None) -> dict:
        config = reasoning or {}
        effort = config.get("effort")
        if config.get("enabled") is False or effort == "none":
            return {"thinking": "off"} if "off" in self.thinking else {}
        if effort == "switchboard-on":
            return {"thinking": "on"} if "on" in self.thinking else {}
        if effort == "switchboard-auto":
            return {"thinking": "auto", "effort": "auto"}
        return {"effort": effort} if effort in self.effort else {}


def _mapping(value):
    return value if isinstance(value, dict) else {}


def prepare_switchboard_chat_params(params: dict) -> None:
    overrides = params.get("request_overrides") or {}
    controls = overrides.get(SWITCHBOARD_CONTROLS)
    if not isinstance(controls, dict):
        return
    overrides = dict(overrides)
    overrides.pop(SWITCHBOARD_CONTROLS)
    # Recent OpenAI SDKs validate auth against per-request headers, not defaults.
    # Omit at that boundary too so this keyless route stays keyless on the wire.
    from openai import Omit
    overrides["extra_headers"] = {**(overrides.get("extra_headers") or {}), "Authorization": Omit()}
    body = SwitchboardControls(**controls).request_body(params.get("reasoning_config"))
    if body:
        overrides["extra_body"] = {**(overrides.get("extra_body") or {}), **body}
    # Only the selected model's reviewed Switchboard fields belong on this wire.
    params.update(reasoning_config=None, supports_reasoning=False, is_kimi=False, is_tokenhub=False,
                  request_overrides=overrides)


def _seat(value) -> Seat | None:
    row = _mapping(value)
    directory, identity = row.get("directory"), row.get("identity_sha256")
    if isinstance(directory, str) and isinstance(identity, str) and identity:
        root = Path(directory).expanduser()
        if root.is_absolute():
            return Seat(root.resolve(), identity)
    return None


def _switchboard_url(value) -> str:
    if not isinstance(value, str):
        return ""
    url = urlsplit(value)
    if (url.scheme in ("http", "https") and url.hostname and not
            (url.username or url.password or url.query or url.fragment) and url.path.rstrip("/") == "/v1"):
        return value.rstrip("/")
    return ""


def bindings(config: dict) -> Bindings:
    raw = _mapping(config.get("fork_subscriptions"))
    accounts = _mapping(raw.get("accounts"))
    bound = [_seat(accounts.get(key)) for key in CLAUDE_SEATS]
    # Seats that share a directory or an identity are ambiguous: unbind every one involved.
    seats = tuple(
        seat if seat and not any(other and other is not seat and (
            other.directory == seat.directory or other.identity_sha256 == seat.identity_sha256) for other in bound)
        else None
        for seat in bound)
    switchboard = _mapping(raw.get("switchboard"))
    engines = switchboard.get("engines")
    engines = tuple(key for key in engines if isinstance(key, str) and key and "/" not in key) if isinstance(engines, list) else ()
    return Bindings(raw.get("enabled") is True, str(_mapping(accounts.get(CODEX)).get("identity_sha256") or ""),
                    seats, isinstance(accounts.get(ANTIGRAVITY), dict),
                    _switchboard_url(switchboard.get("base_url")), engines)


def identity_hash(value: str) -> str:
    return hashlib.sha256(value.strip().casefold().encode()).hexdigest()


def _codex(binding: Bindings, *, read_only=True):
    # Resolve only the already-authorized Codex route. Check its principal and official endpoint
    # before passing the bearer to the existing account probe or the inference transport.
    if not binding.openai_sha256:
        raise ValueError("OpenAI subscription is unbound")
    creds = resolve_codex_runtime_credentials(read_only=True)
    _verify_codex(binding.openai_sha256, creds)
    if _codex_access_token_is_expiring(creds["api_key"], 0):
        key = _fresh_cli_codex_access(binding.openai_sha256, creds["base_url"], creds["api_key"])
        if key:
            return {**creds, "api_key": key}
        if not read_only:
            raise ValueError("Refresh the bound OpenAI login using the official Codex client")
    return creds


def _fresh_cli_codex_access(expected_identity: str, base_url: str, current_key: str) -> str | None:
    if not _official_codex_endpoint(base_url) or not adopt_external_logins_enabled():
        return None
    key = (_import_codex_cli_tokens() or {}).get("access_token")
    if not isinstance(key, str) or key == current_key or _codex_access_token_is_expiring(key, 0):
        return None
    try:
        _verify_codex(expected_identity, {"auth_mode": "chatgpt", "base_url": base_url, "api_key": key})
    except ValueError:
        return None
    return key


def read_rotated_codex_access(current_key: str, base_url: str) -> str | None:
    """Pick up a renewed token from the bound account without redeeming an OAuth grant."""
    principal = _codex_snapshot_identity(current_key)
    if not principal or not _official_codex_endpoint(base_url):
        return None
    expected_identity = identity_hash(principal)
    try:
        creds = resolve_codex_runtime_credentials(read_only=True)
        _verify_codex(expected_identity, creds)
    except AuthError:
        creds = {}
    except ValueError:
        return None
    key = creds.get("api_key")
    if not (key and key != current_key and creds["base_url"].rstrip("/") == base_url.rstrip("/")
            and not _codex_access_token_is_expiring(key, 0)):
        key = _fresh_cli_codex_access(expected_identity, base_url, current_key)
    if key:
        load_account_metadata(key, base_url)
        return key
    return None


def _official_codex_endpoint(base_url: str) -> bool:
    try:
        url = urlsplit(base_url)
    except ValueError:
        return False
    return (url.scheme == "https" and url.netloc == "chatgpt.com" and url.path.rstrip("/") == "/backend-api/codex"
            and not (url.query or url.fragment))


def _verify_codex(expected_identity, creds):
    principal = _codex_snapshot_identity(creds.get("api_key"))
    if (creds.get("auth_mode") != "chatgpt" or not principal or
            identity_hash(principal) != expected_identity or not _official_codex_endpoint(creds.get("base_url") or "")):
        raise ValueError("OpenAI subscription binding could not be verified")


def _claude_env(seat: Seat):
    env = {key: os.environ[key] for key in ("HOME", "PATH", "LANG", "USER", "LOGNAME", "SystemRoot", "PATHEXT")
           if key in os.environ}
    return {**env, "CLAUDE_CONFIG_DIR": str(seat.directory)}


def _claude_profile(seat: Seat):
    profile = get_provider_profile(DIRECTSDK)
    if profile is None or not profile.process_command or not seat.directory.is_dir():
        raise ClaudeBindingUnavailable("Claude subscription binding is unavailable")
    command = locate_command(profile.process_command).command
    if not command:
        raise ClaudeBindingUnavailable("Claude CLI is unavailable")
    try:
        result = subprocess.run([*command, *(profile.process_args or ()), "auth", "status"],
                                env=_claude_env(seat), capture_output=True, text=True, timeout=5, check=True)
        account = _mapping(json.loads(result.stdout))
    except (OSError, subprocess.SubprocessError, ValueError):
        raise ClaudeBindingUnavailable("Claude subscription identity could not be verified") from None
    identity = account.get("email")
    if (account.get("loggedIn") is not True or account.get("authMethod") != "claude.ai"
            or account.get("apiProvider") != "firstParty" or not account.get("subscriptionType")
            or not isinstance(identity, str) or identity_hash(identity) != seat.identity_sha256):
        raise ValueError("Claude subscription identity could not be verified")
    return profile, command[0], f"claude-config-dir:{seat.directory}"


def pinned_runtime(provider: str, config: dict, model: str) -> dict | None:
    if provider not in ROUTES:
        return None
    bound = bindings(config)
    if not bound.enabled:
        raise ValueError("Fork subscription routing is disabled")
    if provider in CLAUDE_SEATS:
        seat = bound.claude[CLAUDE_SEATS.index(provider)]
        if seat is None:
            raise ValueError("Claude subscription seat is unbound")
        profile, command, selector = _claude_profile(seat)
        return {"provider": DIRECTSDK, "requested_provider": provider, "base_url": profile.base_url,
                "api_key": selector, "api_mode": "chat_completions", "command": command,
                "args": list(profile.process_args or ())}
    if provider == OPENAI_ROUTE:
        creds = _codex(bound, read_only=False)
        load_account_metadata(creds["api_key"], creds["base_url"])
        return {"provider": "openai-codex", "requested_provider": provider, "api_mode": "codex_responses",
                "api_key": creds["api_key"], "base_url": creds["base_url"]}
    if provider == DEEPSEEK_ROUTE:
        creds = resolve_api_key_provider_credentials(DEEPSEEK)
        if not creds["api_key"]:
            raise ValueError("Add DEEPSEEK_API_KEY to use DeepSeek")
        return {"provider": DEEPSEEK, "requested_provider": provider, "api_mode": "chat_completions",
                "api_key": creds["api_key"], "base_url": creds["base_url"]}
    controls = (_local_models(bound) or {}).get(model)
    if controls is None:
        raise ValueError("Select a registered Archie model through Switchboard")
    return {"provider": "custom", "requested_provider": provider, "api_mode": "chat_completions",
            "base_url": bound.switchboard, "api_key": "no-key-required", "request_overrides": {
                "extra_headers": SWITCHBOARD_HEADERS.copy(), SWITCHBOARD_CONTROLS: asdict(controls)}}


def _window(used, reset=None) -> dict:
    if (not isinstance(used, (int, float)) or isinstance(used, bool)
            or not math.isfinite(used) or not 0 <= used <= 100):
        return UNKNOWN.copy()
    data = {"status": "known", "remaining_pct": 100 - used}
    if isinstance(reset, datetime):
        data["resets_at"] = reset.timestamp()
    elif isinstance(reset, (int, float)) and not isinstance(reset, bool) and math.isfinite(reset):
        data["resets_at"] = reset
    return data


def _row(key, stamp, short=UNKNOWN, week=UNKNOWN):
    return {"id": key, "label": LABELS[key], "observed_at": stamp,
            "five_hour": short.copy(), "weekly": week.copy()}


def _openai(bound, now):
    creds = _codex(bound)
    snapshot = _fetch_codex_account_usage_read_only(creds["base_url"], creds["api_key"])
    windows = _mapping((snapshot.raw or {}).get("rate_limit")) if snapshot else {}
    by_duration = {
        row.get("limit_window_seconds"): _window(row.get("used_percent"), row.get("reset_at"))
        for row in map(_mapping, windows.values())
        if type(row.get("limit_window_seconds")) is int
    }
    return _row(CODEX, now, by_duration.get(18000, UNSUPPORTED),
                by_duration.get(604800, UNSUPPORTED if windows else UNKNOWN))


def _claude(key, seat, now):
    profile, _, selector = _claude_profile(seat)
    snapshot = profile.fetch_account_usage(api_key=selector)
    if not snapshot or snapshot.unavailable_reason:
        return _row(key, now)
    windows = {item.label: _window(item.used_percent, item.reset_at) for item in snapshot.windows if item.scope == "account"}
    row = _row(key, now, windows.get("Current session", UNSUPPORTED), windows.get("Current week", UNSUPPORTED))
    # DirectSDK's current account-usage contract exposes this only as a display line. The raw
    # value takes precedence if the adapter supplies it; absence or an unknown format is not off.
    extra = _mapping(_mapping(snapshot.raw).get('extra_usage')).get('is_enabled')
    if type(extra) is not bool and snapshot.source == 'claude_code_get_usage':
        extra = next((not (line == 'Extra usage: off' or line.startswith('Extra usage: off ('))
                      for line in snapshot.details if line.startswith('Extra usage: ')), None)
    if type(extra) is not bool:
        extra = None
    return {**row, 'extra_usage_enabled': extra}


def _agy_window(bucket):
    fraction = bucket.get("remaining_fraction")
    reset = bucket.get("reset_time")
    if (not isinstance(fraction, (int, float)) or isinstance(fraction, bool)
            or not 0 <= fraction <= 1):
        return UNKNOWN.copy()
    try:
        reset = datetime.fromisoformat(reset) if isinstance(reset, str) else reset
    except ValueError:
        reset = None
    if isinstance(reset, datetime) and reset.tzinfo is None:
        reset = None
    return _window(100 - 100 * fraction, reset)


def _agy_group(group):
    windows = {}
    buckets = group.get("buckets")
    for bucket in map(_mapping, buckets if isinstance(buckets, list) else ()):
        kind = bucket.get("window")
        key = WINDOW_NAMES.get(kind) if isinstance(kind, str) else None
        if key:
            windows[key] = UNKNOWN.copy() if key in windows else _agy_window(bucket)
    return {key: windows.get(key, UNKNOWN.copy()) for key in WINDOW_NAMES.values()}


def _agy_row(now, payload=None):
    data = _mapping(_mapping(_mapping(payload).get("command")).get("data"))
    groups = data.get("groups")
    by_name = {}
    for group in map(_mapping, groups if isinstance(groups, list) else ()):
        label = group.get("label") or group.get("name")
        if isinstance(label, str) and label.strip():
            label = label.strip()
            by_name[label] = _agy_group(group if label not in by_name else {})
    return {**_row(ANTIGRAVITY, now), **by_name.pop(GEMINI_GROUP, {}),
            "bucket_label": GEMINI_GROUP, "identity_note": AGY_IDENTITY_NOTE,
            "groups": [{"label": label, **windows} for label, windows in by_name.items()]}


def _antigravity(now):
    command = locate_command("agy").command
    if not command:
        return _agy_row(now)
    # Restrict the child to the OS login context used by the official CLI.
    env = {key: os.environ[key] for key in ("HOME", "PATH", "LANG", "USER", "LOGNAME", "SystemRoot", "PATHEXT",
                                          "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS")
           if key in os.environ}
    try:
        result = subprocess.run([*command, "usage", "--json"], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=8, check=True)
        return _agy_row(now, json.loads(result.stdout))
    except (OSError, ValueError, subprocess.SubprocessError):
        return _agy_row(now)


def _read_row(key, probe, now):
    if probe:
        try:
            return probe()
        except (OSError, ValueError, LookupError, RuntimeError, httpx.HTTPError, subprocess.SubprocessError):
            pass
    return _row(key, now, UNSUPPORTED if key == CODEX else UNKNOWN)


def _collect(bound, now):
    probes = {CODEX: lambda: _openai(bound, now),
              ANTIGRAVITY: (lambda: _antigravity(now)) if bound.antigravity else None}
    for key, seat in zip(CLAUDE_SEATS, bound.claude):
        probes[key] = (lambda key=key, seat=seat: _claude(key, seat, now)) if seat else None
    with ThreadPoolExecutor(max_workers=len(LABELS)) as pool:
        futures = [pool.submit(copy_context().run, _read_row, key, probes[key], now) for key in LABELS]
        return {"enabled": True, "ttl_s": TTL, "accounts": [future.result() for future in futures]}


_THREAD_PROBE_COOLDOWN = 30


def _refresh(bound, home, now, done, *, force=False):
    try:
        summary = _collect(bound, now)
        from hermes_cli.models import _store_cache_entry
        rows = [row for row in summary['accounts'] if row['id'] in (*CLAUDE_SEATS, CODEX)]
        _store_cache_entry(_quota_cache_key(bound), {'at': now, 'quota': {'accounts': rows}})
        with _LOCK:
            _CACHE[home] = (bound, now, summary)
    finally:
        try:
            if force:
                from hermes_cli.models import _store_cache_entry
                # A failed probe is throttled too, without changing the quota snapshot.
                _store_cache_entry(_quota_cache_key(bound) + ':probe', {'at': time.time()})
        finally:
            with _LOCK:
                _REFRESHING.pop(home, None)
                done.set()


def _cached(bound, home, now, *, wait, force=False):
    with _LOCK:
        cached = _CACHE.get(home)
        if not force and cached and cached[0] == bound and 0 <= now - cached[1] < TTL:
            return cached[2]
        done = _REFRESHING.get(home)
        if done is None:
            if force and _thread_probe_cooling(bound, now):
                return None
            done = _REFRESHING[home] = Event()
            spawn_context_thread(target=_refresh, args=(bound, home, now, done), kwargs={'force': force},
                                 name="fork-subscription-usage").start()
    if wait:
        done.wait(21)
        with _LOCK:
            cached = _CACHE.get(home)
    return cached[2] if cached and cached[0] == bound else None


def summary(config: dict, *, refresh=False, wait=False, thread_policy=False) -> QuotaSummary:
    bound, home, now = bindings(config), Path(get_hermes_home()).resolve(), time.time()
    if not bound.enabled:
        return QuotaSummary({"enabled": False, "ttl_s": TTL, "accounts": []}, bound)
    if thread_policy:
        data = _thread_quota(bound)
        routes = [route for route, seat in zip(CLAUDE_SEATS, bound.claude) if seat is not None]
        if bound.openai_sha256:
            routes.append(OPENAI_ROUTE)
        if wait and _thread_quota_needs_refresh(data, routes):
            _cached(bound, home, now, wait=True, force=True)
            data = _thread_quota(bound)
        return QuotaSummary(data, bound)
    data = _collect(bound, now) if refresh else _cached(bound, home, now, wait=wait)
    if data is None:
        data = {"enabled": True, "ttl_s": TTL, "accounts": [
            _agy_row(None) if key == ANTIGRAVITY and bound.antigravity
            else _row(key, None, UNSUPPORTED if key == CODEX else UNKNOWN) for key in LABELS]}
    aged = _with_age(data, time.time())
    for row in aged['accounts']:
        row.pop('extra_usage_enabled', None)
    return QuotaSummary(aged, bound)


def _with_age(data, now):
    rows = []
    for row in data["accounts"]:
        stamp = row["observed_at"]
        age = max(0, now - stamp) if stamp is not None else None
        aged = _age_windows(row, age, now)
        if "groups" in row:
            aged["groups"] = [_age_windows(group, age, now) for group in row["groups"]]
        rows.append({**aged, "age_s": age})
    return {**data, "accounts": rows}


def _age_windows(row, age, now):
    aged = row.copy()
    for key in WINDOW_NAMES.values():
        window = row[key]
        reset = window.get("resets_at")
        expired = age is None or age >= TTL or (reset is not None and reset <= now)
        aged[key] = {**window, "status": "stale"} if window["status"] == "known" and expired else window.copy()
    return aged


def _spent(row: dict, window: str) -> bool:
    reading = row.get(window) or {}
    return reading.get("status") == "known" and reading["remaining_pct"] <= 0


def auto_pick(data: QuotaSummary) -> tuple[str, str, str]:
    snapshot = _cached_catalog(data.bound, refresh=False, non_blocking=True)
    if snapshot is None:
        raise AuthorityRefusal("model_resolution_failed", detail="Subscription models are loading. Retry Auto shortly.")
    return _rank_auto(data, snapshot.verified_models)


def _rank_auto(data: dict, models: dict[str, list[str]]) -> tuple[str, str, str]:
    """Rank verified account inventory by quota, keeping a route available when all quotas are spent."""
    rows = {row["id"]: row for row in data["accounts"]}
    seats = {key: rows.get(key, {}) for key in CLAUDE_SEATS if models.get(key)}
    known = {key: row["five_hour"]["remaining_pct"] for key, row in seats.items()
             if row.get("five_hour", {}).get("status") == "known"}
    eligible = [key for key, pct in known.items() if pct > 5 and not _spent(seats[key], "weekly")]
    if PRIMARY_SEAT in eligible:
        route = PRIMARY_SEAT
    elif eligible:
        route = max(eligible, key=known.__getitem__)
    else:
        openai = rows.get(CODEX, {})
        unread = [key for key, row in seats.items() if key not in known and not _spent(row, "weekly")]
        if models.get(OPENAI_ROUTE):
            openai_spent = _spent(openai, "five_hour") or _spent(openai, "weekly")
            route = unread[0] if openai_spent and unread else OPENAI_ROUTE
        elif seats:
            route = next(iter(unread or seats))
        else:
            raise AuthorityRefusal("model_resolution_failed", detail="No verified subscription models are available for Auto")
    preferred, effort = (SOL, "high") if route == OPENAI_ROUTE else (OPUS, "medium")
    return route, preferred if preferred in models[route] else models[route][0], effort


def _thread_claude_has_room(row: dict) -> bool:
    windows = (row.get('five_hour') or {}, row.get('weekly') or {})
    return row.get('extra_usage_enabled') is False and all(
        window.get('status') == 'known' and window['remaining_pct'] > 5 for window in windows
    )


def _thread_openai_has_room(row: dict) -> bool:
    # Some subscription plans publish only one window. Unsupported is not the same as unread.
    windows = (row.get('five_hour') or {}, row.get('weekly') or {})
    known = [window for window in windows if window.get('status') == 'known']
    return bool(known) and all(window['remaining_pct'] > 5 for window in known) and all(
        window.get('status') in ('known', 'unsupported') for window in windows
    )


def rank_thread_accounts(data: dict, candidates: dict[str, str], *, now: float) -> str | None:
    """Choose a subscription for an agent-started thread; leave personal Auto unchanged.

    The quota feed has utilization percentages, not comparable plan capacities. Use percentages to
    avoid saturated windows, not as a measure of tokens. Favor imminent resets only with room in
    both windows. Unknown readings are ineligible, not exhausted. A verified Codex plan that reports
    only one window can be used if that window has room and the other is unsupported.
    """
    rows = {row['id']: row for row in data['accounts']}
    eligible = {}
    for key in CLAUDE_SEATS:
        if key not in candidates:
            continue
        row = rows.get(key, {})
        if not _thread_claude_has_room(row):
            continue
        windows = [row[name] for name in ('five_hour', 'weekly')]
        headroom = min(window['remaining_pct'] for window in windows)
        resets = [window['resets_at'] for window, horizon in zip(windows, (1800, 3600))
                  if window.get('resets_at') is not None and 0 < window['resets_at'] - now <= horizon]
        upcoming = min(resets) - now if resets and headroom >= 25 else None
        eligible[key] = (upcoming is not None, -(upcoming or 0), headroom)
    if eligible:
        return max(eligible, key=eligible.__getitem__)
    if OPENAI_ROUTE in candidates and _thread_openai_has_room(rows.get(CODEX, {})):
        return OPENAI_ROUTE
    return None


def _thread_candidates(snapshot, supported, model_for):
    from agent.auto_route import named_id
    from hermes_cli.seat_capability import can_run

    return {route: model for route in supported
            if (model := named_id(model_for(route), snapshot.verified_models.get(route, ())))
            and (route == OPENAI_ROUTE or can_run(route, model))}


def thread_subscription(config: dict, *, claude_model: str, openai_model: str,
                        explicit: str | None = None) -> tuple[str, str]:
    """Select the exact offered model on a subscription, never an API or local inference route."""
    data = summary(config, thread_policy=True)
    snapshot = _cached_catalog(data.bound, refresh=False, non_blocking=True)
    if snapshot is None:
        raise AuthorityRefusal('model_resolution_failed', detail='Subscription models are loading; retry shortly.')
    provider, _, requested = (explicit or '').rpartition(':')
    supported = (*CLAUDE_SEATS, OPENAI_ROUTE)
    if provider and provider not in supported:
        raise AuthorityRefusal('model_resolution_failed', detail='Choose a verified subscription model.')
    candidates = _thread_candidates(snapshot, (provider,) if provider else supported,
                                    lambda route: requested if explicit else
                                    (openai_model if route == OPENAI_ROUTE else claude_model))
    if explicit and not candidates:
        offered = sorted({model for route in supported for model in snapshot.verified_models.get(route, ())})
        raise AuthorityRefusal('model_resolution_failed', detail=f'No subscription login offers "{requested}". '
                               f"Choose one of: {', '.join(offered)}.")
    route = rank_thread_accounts(data, candidates, now=time.time())
    if route is None:
        detail = ('No subscription with verified room offers the selected model.' if explicit else
                  'No Claude login has verified room and the OpenAI subscription has no available route.')
        raise AuthorityRefusal('model_resolution_failed', detail=detail)
    return route, candidates[route]


def _quota_cache_key(bound):
    return 'fork-thread-quota:' + hashlib.sha256(repr(bound).encode()).hexdigest()


def _thread_probe_cooling(bound, now):
    from hermes_cli.models import _load_provider_models_cache
    cached = _mapping(_load_provider_models_cache().get(_quota_cache_key(bound) + ':probe'))
    at = cached.get('at')
    return isinstance(at, (int, float)) and 0 <= now - at < _THREAD_PROBE_COOLDOWN


def _thread_quota(bound):
    """Read the profile's shared snapshot, including in a freshly started worker."""
    from hermes_cli.models import _load_provider_models_cache

    cached = _mapping(_load_provider_models_cache().get(_quota_cache_key(bound)))
    now = time.time()
    if isinstance(cached.get('at'), (int, float)) and 0 <= now - cached['at'] < TTL:
        data = _mapping(cached.get('quota'))
        try:
            return _with_age(data, now)
        except (KeyError, TypeError, ValueError):
            pass  # Unreadable cache is unknown quota, not allowance.
    return {'accounts': []}


class ThreadSubscriptionUnavailable(AuthorityRefusal):
    """A typed refusal with safe copy for the board's stringified failure report."""

    def __init__(self, detail: str):
        super().__init__('model_resolution_failed', detail=detail)

    def __str__(self) -> str:
        return f'{self.reason}: {self.detail}'


def _thread_quota_needs_refresh(data, candidates):
    eligible_ids = {CODEX if route == OPENAI_ROUTE else route for route in candidates}
    rows = [row for row in data['accounts'] if row['id'] in eligible_ids]
    return bool(eligible_ids - {row['id'] for row in rows}) or any(
        row[name]['status'] == 'stale' for row in rows for name in ('five_hour', 'weekly')
    )


def thread_runtime(provider: str | None, config: dict, model: str, *, for_turn: bool,
                   exclude=(), fixed_login=False, refresh_quota=False) -> dict:
    """Keep the selected login if eligible; move only to a verified login with the same model."""
    original = provider
    bound = bindings(config)
    if not bound.enabled or provider not in (*CLAUDE_SEATS, OPENAI_ROUTE):
        raise ThreadSubscriptionUnavailable('Agent-started threads require a subscription route.')
    if for_turn:
        data = _thread_quota(bound)
        snapshot = _cached_catalog(bound, refresh=False, non_blocking=True)
        compatible = (provider,) if fixed_login or provider == OPENAI_ROUTE else CLAUDE_SEATS
        candidates = _thread_candidates(snapshot, (route for route in compatible if route not in exclude),
                                        lambda _: model) if snapshot is not None else {}
        # The already-saved model is exact: do not silently change its context variant on retry.
        candidates = {key: value for key, value in candidates.items() if value == model}
        if refresh_quota and not exclude and candidates and _thread_quota_needs_refresh(data, candidates):
            # Only an off-loop admission opts into this wait; metadata lookups and in-turn
            # failover stay cache-only. A window can reset before the cached envelope expires.
            _cached(bound, Path(get_hermes_home()).resolve(), time.time(), wait=True, force=True)
            data = _thread_quota(bound)  # Never use the old allowance returned on timeout.
        now = time.time()
        selected = (provider if provider in candidates and rank_thread_accounts(data, {provider: model}, now=now)
                    else rank_thread_accounts(data, candidates, now=now))
        if selected is None:
            raise ThreadSubscriptionUnavailable(
                'No eligible subscription offers this model with fresh quota and paid extra usage off. '
                'Refresh subscription usage, then retry the saved message.')
        provider = selected
    try:
        runtime = pinned_runtime(provider, config, model)
    except (OSError, ValueError, RuntimeError) as exc:
        raise ThreadSubscriptionUnavailable('The selected subscription is unavailable.') from exc
    if runtime is None:
        raise ThreadSubscriptionUnavailable('The selected subscription is unavailable.')
    if original != provider:
        from hermes_cli.seat_capability import switch_note
        runtime['seat_note'] = switch_note(provider, model)
    return runtime


def _reviewed_controls(raw) -> SwitchboardControls:
    raw = _mapping(raw)
    if raw.get("status") != "reviewed":
        return SwitchboardControls()
    effort, thinking = raw.get("effort"), raw.get("thinking")
    return SwitchboardControls(
        tuple(value for value in SWITCHBOARD_EFFORTS if value == "auto" or (isinstance(effort, list) and value in effort)),
        tuple(value for value in SWITCHBOARD_THINKING if value == "auto" or (isinstance(thinking, list) and value in thinking)),
        raw.get("legacy_openai_controls") is True,
    )


def _local_models(bound) -> dict[str, SwitchboardControls] | None:
    if not bound.switchboard or not (ARCHIE_ENGINES & set(bound.engines)):
        return {}
    try:
        response = httpx.get(bound.switchboard + "/models", headers=SWITCHBOARD_HEADERS, timeout=3, trust_env=False)
        response.raise_for_status()
        rows = response.json()["data"]
    except (httpx.HTTPError, ValueError, KeyError, TypeError):
        return None
    if not isinstance(rows, list):
        return None
    models = {}
    for item in rows:
        row = _mapping(item)
        model, owner = row.get("id"), row.get("owned_by")
        if (isinstance(model, str) and model and not row.get("hidden")
                and owner in bound.engines and owner in ARCHIE_ENGINES):
            models.setdefault(model, _reviewed_controls(row.get("capabilities")))
    return models


def _claude_models(seat: Seat | None) -> list[str] | None:
    if seat is None:
        return []
    try:
        profile, command, selector = _claude_profile(seat)
    except ClaudeBindingUnavailable:
        return None
    except ValueError:
        return []
    try:
        with external_process_discovery_login(DIRECTSDK, selector):
            live = profile.fetch_models(command=[command, *(profile.process_args or ())], env=_claude_env(seat), timeout=8)
    except (OSError, RuntimeError, subprocess.SubprocessError):
        live = None
    if live is not None:
        return list(live)
    return CuratedFallbackModels(profile.fallback_models)


def _codex_catalog(bound: Bindings) -> tuple[list[str] | None, dict]:
    if not bound.openai_sha256:
        return [], {}
    token, base_url = resolve_codex_catalog_credentials()
    if not token:
        return None, {}
    try:
        _verify_codex(bound.openai_sha256, {"auth_mode": "chatgpt", "api_key": token, "base_url": base_url})
    except ValueError:
        return [], {}
    if _codex_access_token_is_expiring(token, 0):
        token = _fresh_cli_codex_access(bound.openai_sha256, base_url, token)
        if not token:
            return None, {}
    entries = fetch_account_catalog(token, base_url)
    if not entries:
        return CuratedFallbackModels(DEFAULT_CODEX_MODELS), {}
    models = _add_context_variants(_ranked_slugs(entries), _catalog_windows(entries))
    efforts = {entry["slug"].strip(): levels for entry in entries
               if (levels := catalog_reasoning_efforts(entry)) is not None}
    return models, efforts


def _deepseek_models() -> list[str] | None:
    """The key's live models; [] without a key, so the picker shows DeepSeek only when it can run."""
    creds = resolve_api_key_provider_credentials(DEEPSEEK)
    if not creds["api_key"]:
        return []
    profile = get_provider_profile(DEEPSEEK)
    if profile is None:
        return None
    live = profile.fetch_models(api_key=creds["api_key"], base_url=creds["base_url"])
    return CuratedFallbackModels(profile.fallback_models) if live is None else list(live)


def _claude_capability(config: dict, route: str, model: str) -> dict:
    from agent.models_dev import exact_model_entry
    from agent.anthropic_adapter import _thinking_kwargs
    from agent.anthropic_thinking_policy import claude_family_version

    explicit = explicit_route_efforts(route, model, config=config)
    profile = get_provider_profile(DIRECTSDK)
    resolve_efforts = getattr(profile, "supported_reasoning_efforts", None)
    declared = resolve_efforts(model) if resolve_efforts else None
    bare = model.removesuffix("[1m]")
    entry = exact_model_entry("anthropic", bare) or {}
    levels = explicit or declared
    if levels is None:
        levels = catalog_reasoning_efforts(entry)
    reasoning = entry.get("reasoning")
    if levels is None and (reasoning is True or (reasoning is None and claude_family_version(bare))):
        # Use the adaptive/manual wire resolver to identify levels that remain distinct.
        levels = ("none",) if _thinking_kwargs({"enabled": False}, bare, 4096) else ()
        for level in ("low", "medium", "high", "xhigh", "max"):
            wire = _thinking_kwargs({"effort": level}, bare, 4096)
            if wire.get("output_config", {}).get("effort") == level or (
                level in ("low", "medium", "high", "xhigh") and wire.get("thinking", {}).get("type") == "enabled"
            ):
                levels += (level,)
    return _capability(levels or ())


def _capability(levels) -> dict:
    return {"fast": False, "reasoning": any(level != "none" for level in levels),
            "reasoning_efforts": list(levels)}


def _discover_catalog(bound: Bindings) -> tuple[dict[str, list[str] | None], dict, dict | None]:
    with ThreadPoolExecutor(max_workers=len(CLAUDE_SEATS) + 3) as pool:
        claude = [pool.submit(copy_context().run, _claude_models, seat) for seat in bound.claude]
        codex = pool.submit(copy_context().run, _codex_catalog, bound)
        deepseek = pool.submit(copy_context().run, _deepseek_models)
        local = pool.submit(copy_context().run, _local_models, bound)
        models = {slug: future.result() for slug, future in zip(CLAUDE_SEATS, claude)}
        models[OPENAI_ROUTE], efforts = codex.result()
        models[DEEPSEEK_ROUTE] = deepseek.result()
        return models, efforts, local.result()


@dataclass(frozen=True)
class CatalogSnapshot:
    models: dict[str, list[str]]
    efforts: dict[str, tuple[str, ...]]
    local: dict[str, SwitchboardControls]
    verified_models: dict[str, list[str]]


def _cached_catalog(bound: Bindings, *, refresh: bool, non_blocking: bool) -> CatalogSnapshot | None:
    from hermes_cli.models import (
        _cache_entry, _cache_entry_valid, _load_provider_models_cache, _live_result_entry,
        _spawn_swr_refresh, _store_cache_entry,
    )

    fingerprint = hashlib.sha256(repr(bound).encode()).hexdigest()
    cache_key = "fork-subscriptions"
    snapshot = _load_provider_models_cache().get(cache_key)

    def discover():
        started = time.time()
        models, efforts, local = _discover_catalog(bound)
        previous = _load_provider_models_cache().get(cache_key)
        if not _cache_entry_valid(previous, fingerprint, allow_empty=True):
            previous = {}
        previous_rows = _mapping(previous.get("rows"))
        rows = {}
        for slug, ids in models.items():
            old = previous_rows.get(slug)
            if ids is not None and (new := _live_result_entry(fingerprint, ids, old)):
                rows[slug] = new
            elif _cache_entry_valid(old, fingerprint):
                rows[slug] = old
                if slug == OPENAI_ROUTE:
                    efforts = _mapping(previous.get("efforts"))
        local_rows = _mapping(previous.get("local")) if local is None else {
            key: {"effort": list(value.effort), "thinking": list(value.thinking),
                  "legacy_openai_controls": value.legacy_openai_controls}
            for key, value in local.items()
        }
        return {**_cache_entry(fingerprint, [], started), "rows": rows,
                "verified": [slug for slug, ids in models.items() if ids],
                "efforts": {key: list(value) for key, value in efforts.items()}, "local": local_rows}

    if refresh or not non_blocking:
        snapshot = discover()
        _store_cache_entry(cache_key, snapshot)
    else:
        if not _cache_entry_valid(snapshot, fingerprint, allow_empty=True):
            _spawn_swr_refresh(cache_key, discover)
            return None
        if "verified" not in snapshot or time.time() - snapshot["at"] >= TTL:
            _spawn_swr_refresh(cache_key, discover)

    rows = {key: entry for key, entry in _mapping(snapshot.get("rows")).items()
            if key in (*CLAUDE_SEATS, OPENAI_ROUTE, DEEPSEEK_ROUTE) and _cache_entry_valid(entry, fingerprint)}
    models = {key: entry["models"] for key, entry in rows.items()}
    verified = snapshot.get("verified")
    bound_routes = {key for key, seat in zip(CLAUDE_SEATS, bound.claude) if seat is not None}
    if bound.openai_sha256:
        bound_routes.add(OPENAI_ROUTE)
    bound_routes.add(DEEPSEEK_ROUTE)  # bound by its key: without one it lists no models
    verified_models = {key: ids for key, ids in models.items()
                       if key in bound_routes and isinstance(verified, list) and key in verified
                       and not rows[key].get("fallback")}
    efforts = {key: tuple(value) for key, value in _mapping(snapshot.get("efforts")).items()
               if catalog_reasoning_efforts({"reasoning_efforts": value}) is not None}
    local = {
        key: _reviewed_controls({"status": "reviewed", **value})
        for key, value in _mapping(snapshot.get("local")).items()
        if isinstance(key, str) and isinstance(value, dict)
    }
    return CatalogSnapshot(models, efforts, local, verified_models)


def catalog(config, provider="", model="", *, refresh=False, non_blocking=False):
    bound = bindings(config)
    if not bound.enabled:
        return {"fork_subscriptions": False, "providers": [], "provider": provider, "model": model}
    snapshot = _cached_catalog(bound, refresh=refresh, non_blocking=non_blocking)
    if snapshot is None:
        return None
    models, efforts, local = snapshot.models, snapshot.efforts, snapshot.local
    rows = []
    for slug in (*CLAUDE_SEATS, OPENAI_ROUTE):
        ids = models.get(slug, [])
        if slug == OPENAI_ROUTE:
            caps = {}
            for model_id in ids:
                base = model_id.removesuffix("-900k")
                levels = explicit_route_efforts(slug, model_id, config=config) or efforts.get(base)
                caps[model_id] = _capability(codex_supported_efforts(base) if levels is None else levels)
        else:
            caps = {model_id: _claude_capability(config, slug, model_id) for model_id in ids}
        row = {"slug": slug, "name": LABELS[CODEX if slug == OPENAI_ROUTE else slug], "models": ids, "capabilities": caps}
        if slug in CLAUDE_SEATS:
            from hermes_cli.seat_capability import unavailable_models
            row["unavailable_models"] = unavailable_models(slug, ids)  # learned refusals: the picker skips them
        rows.append(row)
    if ids := models.get(DEEPSEEK_ROUTE):
        rows.append({"slug": DEEPSEEK_ROUTE, "name": "DeepSeek", "models": ids, "capabilities": {
            model_id: _capability(explicit_route_efforts(DEEPSEEK_ROUTE, model_id, config=config)
                                  or ("none", *DEEPSEEK_V4_EFFORTS)) for model_id in ids}})
    if local:
        rows.append({"slug": SWITCHBOARD, "name": "Local Inference (Archie)", "models": list(local),
                     "capabilities": {model_id: {
                         "fast": False, "reasoning": controls.effort != ("auto",) or controls.thinking != ("auto",),
                         "switchboard_controls": asdict(controls),
                     } for model_id, controls in local.items()}})
    return {"fork_subscriptions": True, "providers": rows,
            "provider": provider or AUTO, "model": model or "Auto"}
