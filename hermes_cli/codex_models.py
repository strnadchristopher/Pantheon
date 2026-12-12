"""Codex model discovery from API, local cache, and config."""

from __future__ import annotations

import json
import logging
import os
from pathlib import Path
from typing import List, Optional

from hermes_cli.route_identity import normalize_route_base_url

logger = logging.getLogger(__name__)


# Curated offline fallback (first-run, transient API failure). Only slugs the ChatGPT Codex
# OAuth backend actually accepts: the public API's "-pro" variants and the retired slugs in
# hermes_cli/model_retirement.py (gpt-5.5, gpt-5.4, gpt-5.4-mini, gpt-5.3-codex-spark) plus the
# older gpt-5.3-codex / gpt-5.2-codex / gpt-5.1-codex-* return HTTP 400 there ("not supported when
# using Codex with a ChatGPT account"), so listing them leaked dead picker choices (#52492). If
# OpenAI re-enables any, live discovery (_fetch_models_from_api) picks them up automatically.
DEFAULT_CODEX_MODELS: list[str] = [
    "gpt-6-sol",  # Implicit default must also work on plans without GPT-6.2.
    "gpt-6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna"]

# Synthesize a newer slug when live discovery lists an older compatible one. No row may name a
# retired slug, as target or template: synthesis also runs on live catalogs, so a retired template
# would keep inventing rows and a retired target would resurrect a dead picker entry.
_FORWARD_COMPAT_TEMPLATE_MODELS: list[tuple[str, tuple[str, ...]]] = [
    ("gpt-6-sol", ("gpt-5.6-sol",)),
    ("gpt-6-luna", ("gpt-5.6-luna",))]


def _dedupe(model_ids) -> list[str]:
    """Order-preserving dedupe."""
    return list(dict.fromkeys(model_ids))


def _add_forward_compat_models(model_ids: list[str]) -> list[str]:
    """Surface newer Codex slugs missing from live discovery when an older compatible template is
    present (Clawdbot-style synthetic forward-compat catalog)."""
    ordered = _dedupe(model_ids)
    seen = set(ordered)
    for synthetic_model, template_models in _FORWARD_COMPAT_TEMPLATE_MODELS:
        if synthetic_model not in seen and any(template in seen for template in template_models):
            ordered.append(synthetic_model)
            seen.add(synthetic_model)
    return ordered


def _add_context_variants(model_ids: list[str], windows: Optional[dict] = None) -> list[str]:
    """Insert ``<slug>-900k`` large-context picker variants after eligible base slugs.

    ``windows`` is the live account catalog's ``{slug: (context_window, max_context_window)}``; each
    slug is judged by :func:`agent.model_metadata.codex_extended_window`, so a new catalog model with
    a larger max gets its variant with no code change, and a slug the catalog does not extend gets
    none. Slugs without catalog windows (offline hints, forward-compat rows) use the offline allowlist.
    Base slugs keep the cheaper advertised window; the suffix is stripped before the wire.
    """
    from agent.model_metadata import CODEX_CONTEXT_VARIANT_SUFFIX, codex_extended_window

    out: list[str] = []
    present = set(model_ids)
    for model_id in model_ids:
        out.append(model_id)
        variant = model_id + CODEX_CONTEXT_VARIANT_SUFFIX
        if model_id.endswith(CODEX_CONTEXT_VARIANT_SUFFIX) or variant in present or variant in out:
            continue
        if codex_extended_window(model_id, *(windows or {}).get(model_id, (None, None))) is not None:
            out.append(variant)
    return out


def _finalize_codex_models(model_ids: list[str], windows: Optional[dict] = None) -> list[str]:
    """Forward-compat synthesis + large-context variant synthesis."""
    return _add_context_variants(_add_forward_compat_models(model_ids), windows)


def _catalog_windows(entries: object) -> dict[str, tuple[object, object]]:
    """``{slug: (context_window, max_context_window)}`` for the visible rows :func:`_ranked_slugs` lists."""
    visible = set(_ranked_slugs(entries))
    return {
        item["slug"].strip(): (item.get("context_window"), item.get("max_context_window"))
        for item in entries if isinstance(item, dict) and isinstance(item.get("slug"), str) and item["slug"].strip() in visible
    } if isinstance(entries, list) else {}


def codex_model_requires_account_discovery(model: str) -> bool:
    """Whether a Codex model is only advertised after account discovery."""
    from agent.reasoning_effort import is_astra_model, is_gpt62_model
    from hermes_cli.model_normalize import normalize_model_for_provider

    return is_astra_model(model) or is_gpt62_model(normalize_model_for_provider(model, "openai-codex"))


def codex_catalog_credential_identity() -> str:
    """Identity of the credential live discovery would use right now, for the catalog cache key.

    Access/refresh tokens rotate in place while the account-scoped catalog stays authoritative for
    the same ChatGPT principal and route, so the key includes the principal and resolved base URL,
    not the rotating token. An expired token is its own state (per route): ``_codex_catalog`` serves
    the static fallback for it, and that fallback must not outlive the refresh under the healthy
    principal's key. Opaque non-JWT tokens
    fall back to the token itself (the caller hashes every part before anything is persisted).
    """
    from hermes_cli.auth import _codex_access_token_is_expiring
    from hermes_cli.auth_codex import resolve_codex_catalog_credentials

    try:
        # Same credential _codex_catalog lists with, so a quota cooldown keeps the principal's key.
        token, base_url = resolve_codex_catalog_credentials()
        route = normalize_route_base_url(base_url.strip())
    except Exception:  # pytest seat belt: no live catalog either way
        token = ""
    if not token:
        return "missing"
    if _codex_access_token_is_expiring(token, 0):
        return "expired\n" + route
    from agent.credential_pool import _codex_principal_identity

    principal = _codex_principal_identity(token)
    return ("/".join(principal) if principal else token) + "\n" + route


def _ranked_slugs(entries: object) -> list[str]:
    """Visible slugs from a Codex catalog ``models`` list, sorted by (priority, slug), deduped.

    Does not filter on ``supported_in_api``: that flag describes the public OpenAI API, while the
    OAuth-backed Codex backend still accepts slugs marked false there (Codex-only research previews).
    """
    sortable = []
    for item in entries:
        if not isinstance(item, dict):
            continue
        slug = item.get("slug")
        if not isinstance(slug, str) or not 0 < len(slug) <= 256 or any(char.isspace() or not char.isprintable() for char in slug):
            continue
        visibility = item.get("visibility")
        if isinstance(visibility, str) and visibility.strip().lower() in {"hide", "hidden"}:
            continue
        priority = item.get("priority")
        rank = priority if type(priority) is int else 10_000
        sortable.append((rank, slug.strip()))

    sortable.sort()
    return _dedupe(slug for _, slug in sortable)


def _account_metadata_key(access_token: str, base_url: str) -> str:
    from hashlib import sha256
    from agent.account_usage import _codex_snapshot_identity
    from agent.codex_headers import is_official_codex_base_url

    if not is_official_codex_base_url(base_url) or not (identity := _codex_snapshot_identity(access_token)):
        return ""
    return sha256(f"{identity}\n{normalize_route_base_url(base_url)}".encode()).hexdigest()


def _publish_account_metadata(access_token: str, base_url: str, entries: list[dict]) -> None:
    from hermes_cli.models import _cache_entry, _store_cache_entry

    if not entries or not (key := _account_metadata_key(access_token, base_url)):
        return
    from agent.reasoning_effort import catalog_reasoning_efforts

    sanitized = []
    for item in entries:
        row = {"slug": item["slug"]}
        for field in ("context_window", "max_context_window", "max_input_tokens", "max_output_tokens"):
            if type(value := item.get(field)) is int and 0 < value <= 100_000_000:
                row[field] = value
        if (efforts := catalog_reasoning_efforts(item)) is not None:
            row["reasoning_efforts"] = list(efforts)
        sanitized.append(row)
    _store_cache_entry(f"codex-metadata:{key}", {
        **_cache_entry(key, [item["slug"] for item in entries]), "metadata": sanitized})


def load_account_metadata(access_token: str, base_url: str) -> None:
    """Hydrate the verified account's last-good metadata during offline session resolution."""
    from hermes_cli.models import _cache_entry_valid, _load_provider_models_cache
    from agent.model_metadata import remember_codex_account_catalog

    if not (key := _account_metadata_key(access_token, base_url)):
        return
    row = _load_provider_models_cache().get(f"codex-metadata:{key}")
    if _cache_entry_valid(row, key) and isinstance(entries := row.get("metadata"), list):
        remember_codex_account_catalog(access_token, base_url, entries)


def fetch_account_catalog(access_token: str, base_url: Optional[str] = None) -> list[dict]:
    """Fetch model records through the authenticated Codex catalog.

    ``base_url`` is the host the credential is routed to (resolved together with it); the
    catalog is fetched there, never from a host the credential does not belong to (#121486).
    """
    try:
        from agent.model_metadata import _codex_catalog_probe_allowed
        from hermes_cli.auth_codex import _codex_base_url
        catalog_base = (base_url or "").strip().rstrip("/") or _codex_base_url()
        if not _codex_catalog_probe_allowed(access_token, catalog_base):
            return []
        import httpx
        # The per-account catalog needs ChatGPT-Account-ID (else ``{"models":[]}`` with HTTP 200
        # masquerades as "no models") and, for residency-enforced workspaces, the residency header.
        from agent.codex_headers import codex_account_headers
        headers = {"Authorization": f"Bearer {access_token}", **codex_account_headers(access_token)}
        from agent.model_metadata import fetch_codex_catalog_entries
        entries, _status = fetch_codex_catalog_entries(
            lambda url: httpx.get(url, headers=headers, timeout=10), base_url=catalog_base)
    except Exception as exc:  # health: allow BLE001 -- a failed discovery preserves the account cache
        logger.debug("Failed to fetch Codex models from API: %s", type(exc).__name__)
        return []

    if len(entries) > 2048:
        return []
    # Hidden rows still set limits for a manually typed ID; never list them.
    metadata = entries
    visible = set(_ranked_slugs(entries))
    entries = [entry for entry in entries if isinstance(entry, dict)
               and isinstance(entry.get("slug"), str) and entry["slug"].strip() in visible]
    from agent.model_metadata import remember_codex_account_catalog

    remember_codex_account_catalog(access_token, catalog_base, metadata)
    _publish_account_metadata(access_token, catalog_base, entries)
    return entries


def _fetch_models_from_api(access_token: str, base_url: Optional[str] = None) -> list[str]:
    entries = fetch_account_catalog(access_token, base_url)
    return _finalize_codex_models(_ranked_slugs(entries), _catalog_windows(entries))


def _read_default_model(codex_home: Path) -> Optional[str]:
    config_path = codex_home / "config.toml"
    if not config_path.exists():
        return None
    try:
        import tomllib
        import tomllib
        payload = tomllib.loads(config_path.read_text(encoding="utf-8-sig"))
    except Exception:
        return None
    model = payload.get("model") if isinstance(payload, dict) else None
    return model.strip() if isinstance(model, str) and model.strip() else None


def _read_cache_models(codex_home: Path) -> list[str]:
    cache_path = codex_home / "models_cache.json"
    if not cache_path.exists():
        return []
    try:
        raw = json.loads(cache_path.read_text(encoding="utf-8-sig"))
    except Exception:
        return []

    entries = raw.get("models") if isinstance(raw, dict) else None
    return _ranked_slugs(entries if isinstance(entries, list) else [])


def get_codex_model_ids(access_token: Optional[str] = None, base_url: Optional[str] = None) -> list[str]:
    """Available Codex model IDs: live API (if token) > config.toml default > local cache > defaults.

    Pass the ``base_url`` resolved together with ``access_token`` (runtime/pool route) so live
    discovery asks the credential's own host. Without a live answer the result is
    ``CuratedFallbackModels``: a cache placeholder that never replaces a verified catalog, since
    account-gated rows such as Astra are absent from the offline hints."""
    codex_home = Path(os.getenv("CODEX_HOME", "").strip() or str(Path.home() / ".codex")).expanduser()
    if access_token:
        api_models = _fetch_models_from_api(access_token, base_url=base_url)
        if api_models:  # variants were judged against the catalog's windows; never re-add them here
            return _add_forward_compat_models(api_models)
    # Late: models_catalog_static builds its codex table from this module at import time.
    from hermes_cli.models_catalog_static import CuratedFallbackModels

    from hermes_cli.model_retirement import model_retirement

    # A ~/.codex config.toml or models_cache.json written before a retirement still names the
    # dead slug; only these offline hints are filtered, a live catalog stays authoritative.
    default_model = _read_default_model(codex_home)
    hints = [*([default_model] if default_model else []), *_read_cache_models(codex_home), *DEFAULT_CODEX_MODELS]
    return CuratedFallbackModels(_finalize_codex_models([
        m for m in hints
        if not codex_model_requires_account_discovery(m) and model_retirement("openai-codex", m) is None]))
