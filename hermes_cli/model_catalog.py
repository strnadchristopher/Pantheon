"""Operator-configured curation and independent model discovery refresh."""

from __future__ import annotations

import contextvars
import json
import logging
import math
import threading
import time
import urllib.error
import urllib.request
from hashlib import sha256
from pathlib import Path
from typing import Any

from hermes_cli.version_info import hermes_user_agent
from utils import atomic_json_write

logger = logging.getLogger(__name__)

_RETIRED_CATALOG_URLS = frozenset((
    "https://hermes-agent.nousresearch.com/docs/api/model-catalog.json",
    "https://raw.githubusercontent.com/NousResearch/hermes-agent/main/website/static/api/model-catalog.json",
))
DEFAULT_CATALOG_URL = ""
DEFAULT_CATALOG_FALLBACK_URLS: tuple[str, ...] = ()
_MAX_BYTES = 4 * 1024 * 1024
DEFAULT_TTL_MINUTES = 20
# Legacy key, honoured only when the user set it explicitly; ``ttl_minutes`` is the shipped default.
DEFAULT_TTL_HOURS = DEFAULT_TTL_MINUTES / 60.0
DEFAULT_FETCH_TIMEOUT = 8.0
# A broken operator feed is retried outside its failure window.
FETCH_RETRY_DELAY_SECONDS = 300.0
SUPPORTED_SCHEMA_VERSION = 1

_fetch_retry_after: dict[tuple[str, str, str], float] = {}
_fetch_retry_lock = threading.Lock()


def _backoff_key(kind: str, url: str) -> tuple[str, str, str]:
    from hermes_constants import hermes_home_key
    return (hermes_home_key(), kind, url)


def _backing_off(kind: str, url: str) -> bool:
    key = _backoff_key(kind, url)
    with _fetch_retry_lock:
        return time.monotonic() < _fetch_retry_after.get(key, 0.0)


def _note_fetch_result(kind: str, url: str, ok: bool) -> None:
    key = _backoff_key(kind, url)
    with _fetch_retry_lock:
        if ok:
            _fetch_retry_after.pop(key, None)
        else:
            if key not in _fetch_retry_after and len(_fetch_retry_after) >= 256:
                _fetch_retry_after.pop(min(_fetch_retry_after, key=_fetch_retry_after.__getitem__))
            _fetch_retry_after[key] = time.monotonic() + FETCH_RETRY_DELAY_SECONDS


def clear_fetch_backoff() -> None:
    """Forget the active profile's fetch failures so an explicit refresh retries every URL."""
    from hermes_constants import hermes_home_key
    home = hermes_home_key()
    with _fetch_retry_lock:
        for key in [k for k in _fetch_retry_after if k[0] == home]:
            del _fetch_retry_after[key]


def _load_catalog_config() -> dict[str, Any]:
    """Load the ``model_catalog`` config block with defaults filled in."""
    try:
        from hermes_cli.config import load_config
        cfg = load_config() or {}
    except Exception:
        cfg = {}
    raw = cfg.get("model_catalog")
    if not isinstance(raw, dict):
        raw = {}

    # ``ttl_hours`` (legacy) is honoured only when ``ttl_minutes`` is still at its default —
    # load_config() deep-merges the default in, so "present" alone doesn't mean "user-set".
    ttl_minutes = raw.get("ttl_minutes")
    try:
        ttl_minutes = float(ttl_minutes) if ttl_minutes not in (None, "") else DEFAULT_TTL_MINUTES
    except (TypeError, ValueError):
        ttl_minutes = DEFAULT_TTL_MINUTES
    if ttl_minutes == DEFAULT_TTL_MINUTES and raw.get("ttl_hours"):
        try:
            ttl_minutes = float(raw["ttl_hours"]) * 60.0
        except (TypeError, ValueError):
            pass
    if not math.isfinite(ttl_minutes) or ttl_minutes <= 0:
        ttl_minutes = DEFAULT_TTL_MINUTES

    return {
        "enabled": bool(raw.get("enabled", True)),
        "url": str(raw.get("url") or DEFAULT_CATALOG_URL),
        "ttl_hours": ttl_minutes / 60.0,
        "providers": raw.get("providers") if isinstance(raw.get("providers"), dict) else {}}


def _cache_path(url: str = "") -> Path:
    """Disk cache path; imported lazily so tests can monkeypatch home."""
    from hermes_constants import get_hermes_home
    name = f"model_catalog-{sha256(url.encode()).hexdigest()}.json" if url else "model_catalog.json"
    return get_hermes_home() / "cache" / name


def _fetch_manifest(url: str, timeout: float) -> dict[str, Any] | None:
    """HTTP GET the manifest URL and return a validated dict, or None on failure."""
    try:
        req = urllib.request.Request(url, headers={"Accept": "application/json", "User-Agent": hermes_user_agent()})
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = resp.read(_MAX_BYTES + 1)
            data = json.loads(body) if len(body) <= _MAX_BYTES else None
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError, OSError) as exc:
        logger.info("model catalog fetch failed (%s): %s", url, exc)
        return None
    except Exception as exc:  # pragma: no cover — defensive
        logger.info("model catalog fetch errored (%s): %s", url, exc)
        return None
    if not _validate_manifest(data):
        logger.info("model catalog at %s failed schema validation", url)
        return None
    return data


def _fetch_manifest_with_fallback(
    primary_url: str, timeout: float, fallback_urls: tuple[str, ...] = DEFAULT_CATALOG_FALLBACK_URLS
) -> dict[str, Any] | None:
    """First manifest that fetches and validates from ``primary_url`` then ``fallback_urls`` (skipping
    any equal to the primary so a raw-GitHub-configured operator doesn't double-fetch), or None."""
    data = _fetch_manifest(primary_url, timeout)
    if data is not None:
        return data
    for url in fallback_urls:
        if not url or url == primary_url:
            continue
        data = _fetch_manifest(url, timeout)
        if data is not None:
            logger.info("model catalog primary URL failed; using fallback %s", url)
            return data
    return None


def _validate_manifest(data: Any) -> bool:
    """Return True when ``data`` matches the minimum manifest shape."""
    if not isinstance(data, dict):
        return False
    version = data.get("version")
    if type(version) is not int or version != SUPPORTED_SCHEMA_VERSION:
        return False  # future schema we don't understand — refuse rather than guess
    providers = data.get("providers")
    if not isinstance(providers, dict):
        return False
    for pname, pblock in providers.items():
        if not isinstance(pname, str) or not isinstance(pblock, dict):
            return False
        models = pblock.get("models")
        if not isinstance(models, list):
            return False
        if not all(isinstance(m, dict) and isinstance(m.get("id"), str) and 0 < len(m["id"]) <= 256 and m["id"].strip() == m["id"] for m in models):
            return False
    return True


def _read_disk_cache(url: str = "") -> tuple[dict[str, Any] | None, float]:
    """Return ``(data_or_none, mtime)``. mtime is 0 if file is missing."""
    path = _cache_path(url)
    try:
        mtime = path.stat().st_mtime
    except (OSError, FileNotFoundError):
        return (None, 0.0)
    try:
        with path.open("rb") as fh:
            body = fh.read(_MAX_BYTES + 1)
        data = json.loads(body) if len(body) <= _MAX_BYTES else None
    except (OSError, ValueError, RecursionError):
        return (None, 0.0)
    return (data, mtime) if _validate_manifest(data) else (None, 0.0)


def _write_disk_cache(data: dict[str, Any], url: str = "") -> None:
    try:
        atomic_json_write(_cache_path(url), data, indent=None, separators=(",", ":"))
    except OSError as exc:
        logger.info("model catalog cache write failed: %s", exc)


# Stale-while-revalidate: at most one background manifest refresh in flight per cache file (i.e.
# per profile home — profile A's refresh must not suppress profile B's). The refreshed manifest
# lands on disk; the NEXT get_catalog() call picks it up via the mtime check.
_catalog_swr_lock = threading.Lock()
_catalog_swr_inflight: set[str] = set()


def _spawn_catalog_swr_refresh(url: str) -> None:
    """Refresh the catalog manifest off-thread (fire-and-forget, deduped per cache path)."""
    inflight_key = str(_cache_path(url))
    with _catalog_swr_lock:
        if inflight_key in _catalog_swr_inflight or _backing_off("manifest", url):
            return
        _catalog_swr_inflight.add(inflight_key)

    def _refresh() -> None:
        try:
            fetched = _fetch_manifest_with_fallback(url, DEFAULT_FETCH_TIMEOUT)
            _note_fetch_result("manifest", url, fetched is not None)
            if fetched is not None:
                _write_disk_cache(fetched, url)
        except Exception:
            logger.debug("catalog SWR refresh failed", exc_info=True)
        finally:
            with _catalog_swr_lock:
                _catalog_swr_inflight.discard(inflight_key)

    # copy_context: the picker may be serving a profile scoped by the HERMES_HOME ContextVar
    # (tui_gateway ``_profile_scoped``), so the worker must write THAT profile's cache file.
    context = contextvars.copy_context()
    try:
        threading.Thread(target=context.run, args=(_refresh,), daemon=True, name="model-catalog-swr").start()
    except RuntimeError:
        with _catalog_swr_lock:
            _catalog_swr_inflight.discard(inflight_key)


def _catalog_for_url(url: str, ttl_seconds: float, *, force_refresh: bool = False) -> dict[str, Any]:
    if not url or url in _RETIRED_CATALOG_URLS:
        return {}
    data, mtime = _read_disk_cache(url)
    if force_refresh:
        fetched = _fetch_manifest(url, DEFAULT_FETCH_TIMEOUT)
        _note_fetch_result("manifest", url, fetched is not None)
        if fetched is not None:
            _write_disk_cache(fetched, url)
            return fetched
    elif time.time() - mtime >= ttl_seconds:
        _spawn_catalog_swr_refresh(url)
    return data or {}


def get_catalog(*, force_refresh: bool = False) -> dict[str, Any]:
    """Read the optional configured manifest, warming its profile cache off-thread."""
    cfg = _load_catalog_config()
    if not cfg["enabled"]:
        return {}
    return _catalog_for_url(cfg["url"].strip(), cfg["ttl_hours"] * 3600, force_refresh=force_refresh)


def refresh_interval_seconds() -> float:
    """Return the configured catalog TTL in seconds (the gateway poll cadence)."""
    return max(60.0, _load_catalog_config()["ttl_hours"] * 3600.0)


def refresh_catalogs() -> bool:
    """Refresh metadata and eligible discovery sources on the caller's profile worker."""
    settings = _load_catalog_config()
    if not settings["enabled"]:
        return False
    from agent.models_dev import fetch_models_dev
    from hermes_cli.config import load_config
    from hermes_cli.fork_subscriptions import bindings, catalog
    from hermes_cli.inventory import load_picker_context, build_models_payload

    metadata = fetch_models_dev(force_refresh=True)
    manifest = get_catalog(force_refresh=True)
    for override in settings["providers"].values():
        if isinstance(override, dict) and isinstance(url := override.get("url"), str):
            _catalog_for_url(url.strip(), 0, force_refresh=True)
    config = load_config()
    if bindings(config).enabled:
        catalog(config, refresh=True)
    else:
        from hermes_cli.models import fetch_openrouter_models
        fetch_openrouter_models(force_refresh=True)
        build_models_payload(load_picker_context(), explicit_only=True, refresh=True,
                             probe_custom_providers=False)
    return bool(metadata or manifest)


def _fetch_provider_override(provider: str) -> dict[str, Any] | None:
    cfg = _load_catalog_config()
    provider_cfg = cfg["providers"].get(provider)
    if not cfg["enabled"] or not isinstance(provider_cfg, dict):
        return None
    url = provider_cfg.get("url")
    if not isinstance(url, str):
        return None
    return _catalog_for_url(url.strip(), cfg["ttl_hours"] * 3600)


def _block_of(manifest: dict[str, Any] | None, provider: str) -> dict[str, Any] | None:
    block = (manifest or {}).get("providers", {}).get(provider)
    return block if isinstance(block, dict) else None


def _get_provider_block(provider: str) -> dict[str, Any] | None:
    """Return the provider's manifest block, respecting per-provider overrides."""
    return _block_of(_fetch_provider_override(provider), provider) or _block_of(get_catalog(), provider)


def _block_ids(block: dict[str, Any] | None) -> list[tuple[str, dict[str, Any]]]:
    """``(id, entry)`` for every model entry of ``block`` with a non-empty id."""
    models = (block or {}).get("models", [])
    return [(mid, m) for m in models if isinstance(m, dict) and (mid := str(m.get("id") or "").strip())]


def get_curated_openrouter_models() -> list[tuple[str, str]] | None:
    """OpenRouter's curated ``[(id, description), ...]`` from the manifest."""
    rows = _block_ids(_get_provider_block("openrouter"))
    return [(mid, str(m.get("description") or "")) for mid, m in rows] or None


def get_curated_nous_models() -> list[str] | None:
    """Nous Portal's curated model ids from the manifest."""
    return [mid for mid, _ in _block_ids(_get_provider_block("nous"))] or None


def _default_model_from_block(block: dict[str, Any] | None) -> str | None:
    """Id of the model entry labeled ``"default": true``, or None."""
    return next((mid for mid, m in _block_ids(block) if m.get("default")), None)


def get_default_model_from_cache(provider: str) -> str | None:
    """Use a default only from the operator's currently configured sources."""
    cfg = _load_catalog_config()
    if not cfg["enabled"]:
        return None
    settings = cfg["providers"].get(provider)
    override = settings.get("url") if isinstance(settings, dict) else None
    for url in (override, cfg["url"]):
        if isinstance(url, str) and url.strip() and url.strip() not in _RETIRED_CATALOG_URLS:
            found = _default_model_from_block(_block_of(_read_disk_cache(url.strip())[0], provider))
            if found:
                return found
    return None


def seed_cache_from_checkout(project_root: Path | str) -> bool:
    """Overwrite the disk cache with the checkout's ``website/static/api/model-catalog.json``.
    After ``hermes update`` that file IS the newest catalog, so the picker stays current even when
    the remote fetch is bot-gated. Validated, then written via the same atomic writer."""
    src = Path(project_root) / "website" / "static" / "api" / "model-catalog.json"
    try:
        with open(src, encoding="utf-8-sig") as fh:
            data = json.load(fh)
    except (OSError, json.JSONDecodeError) as exc:
        logger.debug("model catalog seed from checkout skipped (%s): %s", src, exc)
        return False
    if not _validate_manifest(data):
        logger.debug("model catalog seed from checkout skipped: invalid manifest at %s", src)
        return False
    _write_disk_cache(data)
    reset_cache()  # drop the in-process copy so the next read picks up the seed
    return True


def reset_cache() -> None:
    """Clear fetch-failure backoff for an explicit refresh."""
    clear_fetch_backoff()
