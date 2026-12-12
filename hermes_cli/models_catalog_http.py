"""Bounded JSON reads for provider model discovery."""

import gzip
import json
import urllib.request
from io import BytesIO
from typing import Any, Optional


def _get_json(
    url: str,
    *,
    timeout: float,
    headers: Optional[dict[str, str]] = None,
    opener=None,
    **open_kwargs: Any,
) -> Any:
    """GET ``url`` and parse the JSON body. ``opener`` defaults to the catalog opener (resolved at
    call time so monkeypatching ``_urlopen_model_catalog_request`` still applies). Raises on failure."""
    from hermes_cli.models import _urlopen_model_catalog_request

    req = urllib.request.Request(url, headers=headers or {})
    with (opener or _urlopen_model_catalog_request)(
        req, timeout=timeout, **open_kwargs
    ) as resp:
        maximum = 16 * 1024 * 1024
        body = resp.read(maximum + 1)
        if (
            req.get_header("Accept-encoding") == "gzip"
            and resp.headers.get("Content-Encoding", "").lower() == "gzip"
        ):
            with gzip.GzipFile(fileobj=BytesIO(body)) as compressed:
                body = compressed.read(maximum + 1)
        if len(body) > maximum:
            raise ValueError("model catalog exceeds size limit")
        return json.loads(body)
