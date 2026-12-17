"""Helpers for synthetic token claims and Desktop request provenance."""
from __future__ import annotations

import base64
import json
import time


def make_jwt(**claims) -> str:
    def seg(obj):
        return base64.urlsafe_b64encode(json.dumps(obj).encode()).rstrip(b"=").decode()
    payload = {"sub": "nas_user:1", "client_id": "nas-anonymous", "account_tier": "anonymous",
               "scope": "inference:invoke", "exp": int(time.time()) + 900, **claims}
    return f"{seg({'alg': 'RS256'})}.{seg(payload)}.sig"


def as_local_desktop_backend(monkeypatch) -> None:
    """Every activity in this test is work for the local Desktop (``process_identity.serving_local_desktop``),
    threads included."""
    from contextvars import ContextVar
    from hermes_cli import process_identity
    monkeypatch.setattr(process_identity, "_SERVING_LOCAL_DESKTOP", ContextVar("serving_local_desktop_test", default=True))
