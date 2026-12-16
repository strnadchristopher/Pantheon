"""Where a config ``${VAR}`` / ``${env:VAR}`` reference takes its value.

Profile secret scopes and multiplexing live in ``agent.secret_scope``, which the installer's tail
does not ship. A process that never loaded it has no scope bound and is not multiplexed, so its
refs read ``os.environ`` without importing it.
"""

from __future__ import annotations

import functools
import logging
import os
import re
import sys
import threading
from contextlib import nullcontext
from pathlib import Path
from typing import Any, Callable, Optional, TypeVar, cast

_F = TypeVar("_F", bound=Callable[..., Any])
logger = logging.getLogger("hermes_cli.config")
_warned_missing_refs: set[tuple[Path, str]] = set()
_warning_lock = threading.Lock()


def _is_non_env_secret_ref(ref: str) -> bool:
    """True for a SecretRef body with a non-env source."""
    return ":" in ref and re.match(r"^[a-z][a-z0-9_-]*:", ref) is not None


def _env_ref_var_name(ref: str) -> Optional[str]:
    """Env-var name a reference reads, or None for a non-env source or empty explicit name."""
    ref = ref.strip()
    if ref.startswith("env:"):
        return ref[len("env:"):].strip() or None
    if _is_non_env_secret_ref(ref):
        return None
    return ref


def warn_missing_env_ref(home: Path, raw: str, name: str) -> None:
    key = (home, raw)
    with _warning_lock:
        first = key not in _warned_missing_refs
        _warned_missing_refs.add(key)
    (logger.warning if first else logger.debug)(
        "Config ref %r: %s is not set in the active profile; keeping the literal placeholder", raw, name)


def _env_ref_lookup(name: str) -> Optional[str]:
    """Resolve the env var behind a ``${VAR}`` / ``${env:VAR}`` ref — plain ``os.environ`` outside
    a profile secret scope (legacy behavior for the default profile).
    Inside a scope (a multiplexed gateway turn, a secondary profile's config load, a cron job) the read goes
    through ``agent.secret_scope.get_secret``: under multiplexing a miss is a miss, never another profile's
    ``os.environ`` value (#84079). Unscoped under multiplexing, a served profile's ref (home override naming
    another home: cron recovery, log routing, sqlite settings) takes that profile's own value, and a name it
    does not hold stays unexpanded like ``get_secret`` fails closed, never the launch value (#133044, #141266).
    Globals still read ``os.environ``."""
    ss = sys.modules.get("agent.secret_scope")
    if ss is None or ss.current_secret_scope() is None:
        if ss is not None and ss.is_multiplex_active() and not ss._is_global_env(name) and (
                ss.override_names_routed_home()):
            return ss.override_home_secret(name)
        return os.environ.get(name)
    return ss.get_secret(name)


def one_override_scope_per_read(read: _F) -> _F:
    """Run a whole config read (expansion, env snapshot, cache-hit check) under one
    ``override_scope_read``: a served profile's secret scope is built once per read, not per ref."""

    @functools.wraps(read)
    def wrapper(*args: Any, **kwargs: Any) -> Any:
        ss = sys.modules.get("agent.secret_scope")
        with ss.override_scope_read() if ss is not None else nullcontext():
            return read(*args, **kwargs)

    return cast(_F, wrapper)
