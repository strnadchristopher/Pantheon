"""Profile transcript paths and live-session exclusions for gateway housekeeping."""

import sys
from pathlib import Path
from typing import Optional

from gateway import session_authorities
from hermes_constants import get_hermes_home


def _launch_sessions_dir(config) -> Optional[tuple[Path, Path]]:
    """``(launch home, its configured transcript dir)``, or ``None`` when the gateway carries none.

    MUST be called outside any profile scope — ``get_hermes_home()`` is what identifies the launch
    home. Consumed by :func:`_profile_sessions_dir`.
    """
    sessions_dir = getattr(config, "sessions_dir", None)
    if sessions_dir is None:
        return None
    return get_hermes_home(), Path(sessions_dir)


def _profile_sessions_dir(launch: Optional[tuple[Path, Path]]) -> Path:
    """Transcript dir of the profile currently in scope.

    ``gateway.sessions_dir`` overrides the LAUNCH profile's transcript dir only; every other served
    profile keeps ``<home>/sessions``. Hardcoding ``<home>/sessions`` for the launch home too wrote
    transcripts to the configured dir while the prune unlinked under the default one, orphaning
    every pruned session's ``.json``/``.jsonl``/``request_dump_*`` forever.
    """
    home = get_hermes_home()
    if launch is not None and Path(launch[0]) == home:
        return Path(launch[1])
    return home / "sessions"


def _collect_live_session_exclude_ids(runner=None) -> tuple[str, ...]:
    """Collect active authority/tui_gateway session IDs (open tabs or executing turns)."""
    ids: set[str] = set()
    authority = session_authorities.active_authority(runner) if runner is not None else None
    if authority is not None:
        for sid, live in list(getattr(authority, "sessions", {}).items()):
            task = getattr(live, "task", None)
            if getattr(live, "subscribers", None) or (task is not None and not task.done()):
                if sid:
                    ids.add(str(sid))
        for sid in list(getattr(authority, "executing", {})):
            if sid:
                ids.add(str(sid))
    srv = sys.modules.get("tui_gateway.server")
    if srv is not None and hasattr(srv, "_sessions") and hasattr(srv, "_sessions_lock"):
        with srv._sessions_lock:
            for sid, sess in list(srv._sessions.items()):
                if not isinstance(sess, dict):
                    continue
                transport = sess.get("transport")
                alive_tab = transport is not None and hasattr(srv, "_transport_is_dead") and not srv._transport_is_dead(transport)
                if sess.get("running") or alive_tab:
                    for k in (sid, sess.get("session_key")):
                        if k:
                            ids.add(str(k))
    return tuple(sorted(ids))
