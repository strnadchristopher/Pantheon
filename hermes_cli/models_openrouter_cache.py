"""Bounded, profile-local cache for the direct OpenRouter listing."""

import json
import logging
import time
from functools import lru_cache
from pathlib import Path

logger = logging.getLogger("hermes_cli.models")


def _openrouter_catalog_disk_ttl() -> float:
    """Same TTL as the catalog manifest this list is filtered from (honours ``model_catalog.ttl_minutes``)."""
    from hermes_cli.model_catalog import refresh_interval_seconds

    return refresh_interval_seconds()


def _openrouter_catalog_disk_path() -> Path:
    from hermes_constants import get_hermes_home

    return get_hermes_home() / "cache" / "openrouter_curated_catalog.json"


def _read_openrouter_catalog_document() -> dict | None:
    path = _openrouter_catalog_disk_path()
    try:
        stat = path.stat()
    except OSError:
        return None
    return _read_document_at_revision(path, stat.st_mtime_ns, stat.st_size)


@lru_cache(maxsize=8)
def _read_document_at_revision(path: Path, mtime_ns: int, size: int) -> dict | None:
    try:
        with path.open("rb") as stream:
            body = stream.read(4 * 1024 * 1024 + 1)
        data = json.loads(body) if len(body) <= 4 * 1024 * 1024 else None
    except (OSError, ValueError, RecursionError):
        return None
    return data if isinstance(data, dict) else None


def openrouter_catalog_limits(model: str) -> dict:
    """The exact official OpenRouter SKU's published limits from the profile's live snapshot."""
    document = _read_openrouter_catalog_document() or {}
    limits = document.get("limits")
    value = limits.get(model) if isinstance(limits, dict) else None
    return value if isinstance(value, dict) else {}


def _read_openrouter_catalog_disk(
    *, allow_stale: bool = False
) -> list[tuple[str, str]] | None:
    """Fresh curated catalog from disk, or None (missing, corrupt, expired, or empty).

    ``allow_stale`` ignores the TTL — the cache-only read path prefers a stale copy over a live GET."""
    obj = _read_openrouter_catalog_document()
    if obj is None:
        return None
    try:
        if (
            not allow_stale
            and time.time() - float(obj.get("fetched_at", 0))
            > _openrouter_catalog_disk_ttl()
        ):
            return None
    except (TypeError, ValueError):
        return None
    items = obj.get("curated")
    if not isinstance(items, list):
        return None
    out = [
        (str(it[0]), str(it[1]))
        for it in items
        if isinstance(it, (list, tuple)) and len(it) == 2
    ]
    return out or None


def _write_openrouter_catalog_disk(
    curated: list[tuple[str, str]], limits: dict | None = None
) -> None:
    from hermes_cli.models import _write_json_cache

    try:
        _write_json_cache(
            _openrouter_catalog_disk_path(),
            {
                "fetched_at": time.time(),
                "curated": [list(c) for c in curated],
                "limits": limits or {},
            },
        )
    except (OSError, TypeError, ValueError) as exc:
        logger.debug("openrouter curated catalog disk write failed: %s", exc)
