"""Exact model metadata for an authenticated Codex account."""

import time
from dataclasses import replace
from typing import Any

from agent.model_metadata_memo_bounds import MEMO_LOCK, bound_codex_caches


def remember_codex_account_catalog(
    access_token: str, base_url: str, entries: list
) -> dict[str, int]:
    """Share authenticated inventory limits and effort declarations with request budgeting."""
    from agent import model_metadata as mm
    from agent.models_dev import CatalogLimits
    from agent.reasoning_effort import catalog_reasoning_efforts

    def token_limit(value):
        return value if type(value) is int and 0 < value <= 100_000_000 else None

    windows, maxima, metadata = {}, {}, {}
    for item in entries[:2048]:
        if not isinstance(item, dict) or not isinstance(item.get("slug"), str):
            continue
        slug = item["slug"].strip()
        if not slug or len(slug) > 256:
            continue
        if (context := token_limit(item.get("context_window"))) is not None:
            windows[slug] = context
        if (maximum := token_limit(item.get("max_context_window"))) is not None:
            maxima[slug] = maximum
        metadata[slug] = (
            CatalogLimits(
                context,
                token_limit(item.get("max_input_tokens")),
                token_limit(item.get("max_output_tokens")),
            ),
            catalog_reasoning_efforts(item),
        )
    if metadata:
        key = mm._codex_oauth_token_fingerprint(access_token, base_url)
        with MEMO_LOCK:
            bound_codex_caches(key)
            mm._codex_oauth_max_context_cache[key] = maxima
            mm._codex_oauth_context_cache[key] = (windows, time.time())
            mm._codex_account_metadata[key] = metadata
    return windows


def cached_codex_entry(access_token: Any, base_url: str, model: str) -> tuple:
    """Resolve only the authenticated account's exact model record."""
    from agent import model_metadata as mm

    if not isinstance(access_token, str) or not access_token:
        return None, None
    key = mm._codex_oauth_token_fingerprint(access_token, base_url)
    cached = mm._codex_oauth_context_cache.get(key)
    if cached and time.time() - cached[1] < mm._CODEX_OAUTH_CONTEXT_CACHE_TTL:
        bare = mm.strip_codex_context_variant_suffix(model)
        limits, levels = mm._codex_account_metadata.get(key, {}).get(bare, (None, None))
        if limits and bare != model:
            limits = replace(
                limits,
                context=mm.codex_extended_window(
                    bare,
                    limits.context,
                    mm._codex_oauth_max_context_cache.get(key, {}).get(bare),
                ),
            )
        return limits, levels
    return None, None


def _codex_catalog_key(keys, slug: str) -> str | None:
    """The catalog key for ``slug``: exact, then case-insensitive in case casing drifts."""
    return (
        slug
        if slug in keys
        else next((k for k in keys if k.lower() == slug.lower()), None)
    )
