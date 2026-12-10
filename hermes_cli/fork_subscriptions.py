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
from agent.memory_provider import spawn_context_thread
from hermes_cli.auth_codex import (
    _codex_access_token_is_expiring,
    resolve_codex_catalog_credentials,
    resolve_codex_runtime_credentials,
)
from hermes_cli.codex_models import get_codex_model_ids
from hermes_constants import get_hermes_home
from hermes_platform.resolver import locate_command
from providers import get_provider_profile

CODEX = "openai"
# The first seat is the preferred (default) Claude subscription.
CLAUDE_SEATS = ("claude-max", "claude-1", "claude-2")
PRIMARY_SEAT = CLAUDE_SEATS[0]
ANTIGRAVITY = "antigravity-cli"
SWITCHBOARD = "fork-switchboard"
AUTO = "fork-auto"
OPENAI_ROUTE = "fork-openai"
DIRECTSDK = "claude-subscription-directsdk-experimental"
OPUS = "claude-opus-5-5"
SOL = "gpt-6.2-sol"
ROUTES = (*CLAUDE_SEATS, OPENAI_ROUTE, SWITCHBOARD)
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
    creds = resolve_codex_runtime_credentials(read_only=True)
    _verify_codex(binding, creds)
    if not read_only:
        creds = resolve_codex_runtime_credentials()
        _verify_codex(binding, creds)
    return creds


def _verify_codex(binding, creds):
    url = urlsplit(creds.get("base_url") or "")
    principal = _codex_snapshot_identity(creds.get("api_key"))
    if (creds.get("auth_mode") != "chatgpt" or not principal or
            identity_hash(principal) != binding.openai_sha256 or url.scheme != "https"
            or url.netloc != "chatgpt.com" or url.path.rstrip("/") != "/backend-api/codex"
            or url.query or url.fragment):
        raise ValueError("OpenAI subscription binding could not be verified")


def _claude_env(seat: Seat):
    env = {key: os.environ[key] for key in ("HOME", "PATH", "LANG", "USER", "LOGNAME", "SystemRoot", "PATHEXT")
           if key in os.environ}
    return {**env, "CLAUDE_CONFIG_DIR": str(seat.directory)}


def _claude_profile(seat: Seat):
    profile = get_provider_profile(DIRECTSDK)
    if profile is None or not profile.process_command or not seat.directory.is_dir():
        raise ValueError("Claude subscription binding is unavailable")
    command = locate_command(profile.process_command).command
    if not command:
        raise ValueError("Claude CLI is unavailable")
    try:
        result = subprocess.run([*command, *(profile.process_args or ()), "auth", "status"],
                                env=_claude_env(seat), capture_output=True, text=True, timeout=5, check=True)
        account = _mapping(json.loads(result.stdout))
    except (OSError, subprocess.SubprocessError, ValueError):
        raise ValueError("Claude subscription identity could not be verified") from None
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
        return {"provider": "openai-codex", "requested_provider": provider, "api_mode": "codex_responses",
                "api_key": creds["api_key"], "base_url": creds["base_url"]}
    controls = _local_models(bound).get(model)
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
    return _row(key, now, windows.get("Current session", UNSUPPORTED), windows.get("Current week", UNSUPPORTED))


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


def _refresh(bound, home, now, done):
    try:
        summary = _collect(bound, now)
        with _LOCK:
            _CACHE[home] = (bound, now, summary)
    finally:
        with _LOCK:
            _REFRESHING.pop(home, None)
            done.set()


def _cached(bound, home, now, *, wait):
    with _LOCK:
        cached = _CACHE.get(home)
        if cached and cached[0] == bound and 0 <= now - cached[1] < TTL:
            return cached[2]
        done = _REFRESHING.get(home)
        if done is None:
            done = _REFRESHING[home] = Event()
            spawn_context_thread(target=_refresh, args=(bound, home, now, done), name="fork-subscription-usage").start()
    if wait:
        done.wait(21)
        with _LOCK:
            cached = _CACHE.get(home)
    return cached[2] if cached and cached[0] == bound else None


def summary(config: dict, *, refresh=False, wait=False) -> dict:
    bound, home, now = bindings(config), Path(get_hermes_home()).resolve(), time.time()
    if not bound.enabled:
        return {"enabled": False, "ttl_s": TTL, "accounts": []}
    data = _collect(bound, now) if refresh else _cached(bound, home, now, wait=wait)
    if data is None:
        data = {"enabled": True, "ttl_s": TTL, "accounts": [
            _agy_row(None) if key == ANTIGRAVITY and bound.antigravity
            else _row(key, None, UNSUPPORTED if key == CODEX else UNKNOWN) for key in LABELS]}
    return _with_age(data, time.time())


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


def auto_pick(data: dict) -> tuple[str, str, str]:
    """Pick Auto's route. Always returns one so a new chat opens even when quota is out.

    A Claude seat wins only with fresh headroom; Claude Max (the primary seat) wins whenever it
    has some, otherwise the seat with the most. Otherwise OpenAI, unless its fresh reading
    says it is spent and a Claude seat is merely unread. The chat then opens on a route that
    may refuse the first turn, and the owner can switch models in it.
    """
    rows = {row["id"]: row for row in data["accounts"]}
    seats = {key: rows[key] for key in CLAUDE_SEATS if key in rows}
    known = {key: row["five_hour"]["remaining_pct"] for key, row in seats.items()
             if row["five_hour"]["status"] == "known"}
    eligible = [key for key, pct in known.items() if pct > 5 and not _spent(seats[key], "weekly")]
    if PRIMARY_SEAT in eligible:
        return PRIMARY_SEAT, OPUS, "medium"
    if eligible:
        return max(eligible, key=known.__getitem__), OPUS, "medium"
    openai = rows.get(CODEX, {})
    if _spent(openai, "five_hour") or _spent(openai, "weekly"):
        unread = [key for key, row in seats.items() if key not in known and not _spent(row, "weekly")]
        if unread:
            return unread[0], OPUS, "medium"
    return OPENAI_ROUTE, SOL, "high"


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


def _local_models(bound) -> dict[str, SwitchboardControls]:
    if not bound.switchboard or not (ARCHIE_ENGINES & set(bound.engines)):
        return {}
    try:
        response = httpx.get(bound.switchboard + "/models", headers=SWITCHBOARD_HEADERS, timeout=3, trust_env=False)
        response.raise_for_status()
        rows = response.json()["data"]
    except (httpx.HTTPError, ValueError, KeyError, TypeError):
        return {}
    models = {}
    for item in rows if isinstance(rows, list) else ():
        row = _mapping(item)
        model, owner = row.get("id"), row.get("owned_by")
        if (isinstance(model, str) and model and not row.get("hidden")
                and owner in bound.engines and owner in ARCHIE_ENGINES):
            models.setdefault(model, _reviewed_controls(row.get("capabilities")))
    return models


def _claude_models(seat: Seat | None) -> list[str]:
    if seat is None:
        return []
    try:
        profile, command, selector = _claude_profile(seat)
    except ValueError:
        return []
    try:
        with external_process_discovery_login(DIRECTSDK, selector):
            live = profile.fetch_models(command=[command, *(profile.process_args or ())], env=_claude_env(seat), timeout=8)
    except (OSError, RuntimeError, subprocess.SubprocessError):
        live = None
    return list(live if live else profile.fallback_models)


def _codex_models(bound: Bindings) -> list[str]:
    if not bound.openai_sha256:
        return []
    token, base_url = resolve_codex_catalog_credentials()
    try:
        _verify_codex(bound, {"auth_mode": "chatgpt", "api_key": token, "base_url": base_url})
    except ValueError:
        return []
    if _codex_access_token_is_expiring(token, 0):
        token = None
    return get_codex_model_ids(access_token=token, base_url=base_url)


def catalog(config, provider="", model=""):
    bound = bindings(config)
    if not bound.enabled:
        return {"fork_subscriptions": False, "providers": [], "provider": provider, "model": model}
    with ThreadPoolExecutor(max_workers=len(CLAUDE_SEATS) + 2) as pool:
        claude = [pool.submit(copy_context().run, _claude_models, seat) for seat in bound.claude]
        codex = pool.submit(copy_context().run, _codex_models, bound)
        local = pool.submit(copy_context().run, _local_models, bound)
        rows = [{"slug": slug, "name": LABELS[slug], "models": future.result()}
                for slug, future in zip(CLAUDE_SEATS, claude)]
        rows.append({"slug": OPENAI_ROUTE, "name": LABELS[CODEX], "models": codex.result()})
        if models := local.result():
            rows.append({"slug": SWITCHBOARD, "name": "Local Inference (Archie)", "models": list(models),
                         "capabilities": {model_id: {
                             "fast": False, "reasoning": controls.effort != ("auto",) or controls.thinking != ("auto",),
                             "switchboard_controls": asdict(controls),
                         } for model_id, controls in models.items()}})
    return {"fork_subscriptions": True, "providers": rows,
            "provider": provider or AUTO, "model": model or "Auto"}
