"""Session status and evidence reads for the stdio gateway."""

import contextlib

from .method_ctx import HandlerRegistry, bind_module

_registry = HandlerRegistry()
method = _registry.method


def _with_session(fn):
    def handler(rid, params: dict):
        session, err = _sess_nowait(params, rid)
        return err or fn(rid, params, session)
    return handler


def _status_row(session: dict, params: dict, key: str) -> dict:
    """Stored row for ``key``: the live session's bound profile db first, else params.profile / launch."""
    if not key:
        return {}
    with _session_db(session) as db:
        if db is not None:
            return _try_get_session(db, key)
        with _profile_db(params) as db2:
            return _try_get_session(db2, key) if db2 else {}


def _try_get_session(db, key: str) -> dict:
    with contextlib.suppress(Exception), _persistence_for(db) as persistence:
        return _row_of(persistence.sessions.get(key)) or {}
    return {}


@method("session.activity")
@_with_session
def _(rid, params: dict, session: dict) -> dict:
    from agent.session_liveness import session_activity

    lookup = _session_lookup_key(session, fallback=params.get("session_id", ""))
    with _session_profile_runtime_scope(session, hydrate_secrets=False):
        evidence = session_activity(lookup, session_key=session.get("session_key") or "", agent=session.get("agent"))
    return _ok(rid, evidence)


@method("session.status")
@_with_session
def _(rid, params: dict, session: dict) -> dict:
    from agent.activity_ledger import format_activity
    from agent.session_liveness import session_activity
    from hermes_cli.status_report import build_status_fields, egress_status_lines, status_lines
    key = session.get("session_key") or params.get("session_id") or ""
    mirror = _metadata_mirror(session)
    # A compute host owns the live route (its mirror outranks a stale in-process agent; same order as _session_info).
    live_agent = session.get("agent")
    agent = None if session.get("_compute_host_active") else live_agent
    fields = build_status_fields(
        key, agent, _status_row(session, params, key),
        model=mirror.get("model") or getattr(live_agent, "model", None),
        provider=mirror.get("provider") or getattr(live_agent, "provider", None),
        tokens=_session_usage_snapshot(session).get("total"), agent_running=bool(session.get("running")),
        home=session.get("profile_home"),
    )
    project = _project_info_for_cwd(_display_session_cwd(session))
    with _session_profile_runtime_scope(session):  # /status's egress section reads the session's own profile
        egress = egress_status_lines()
        liveness = format_activity(session_activity(_session_lookup_key(session, fallback=key),
                                                    session_key=key, agent=agent))
    lines = [
        "Hermes TUI Status", "", *status_lines(fields, "session_id", "path"),
        *([f"Project: {project['name']}"] if project else []),
        *status_lines(fields, "title", "model", "created", "last_activity", "tokens", "agent_running"), *egress]
    lines.append(liveness)
    return _ok(rid, {"output": "\n".join(lines)})


def register(server) -> None:
    bind_module(globals(), server, skip=("_", "_with_session"))
