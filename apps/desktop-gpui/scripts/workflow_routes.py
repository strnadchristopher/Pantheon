"""The scoped HTTP requests supported by the private GPUI pipe."""
import json
from urllib.parse import quote, urlencode


def workflow_path(frame, profile):
    route = frame["http_get"]
    params = dict(frame["params"])
    if route == "/api/sessions/{session_id}/messages":
        session_id = params.pop("session_id")
        route = f"/api/sessions/{quote(session_id, safe='')}/messages"
    elif route not in ("/api/profiles/sessions", "/api/cron/jobs", "/api/routines", "/api/hermes/update/check",
                       "/api/actions/hermes-update/status",
                       "/api/git/status", "/api/git/review/list", "/api/git/file-diff",
                       "/api/fs/read-text", "/api/fs/read-data-url"):
        raise ValueError("unsupported_request")
    return f"{route}?{urlencode({**params, 'profile': profile})}"


def workflow_request(frame, profile):
    if "http_get" in frame:
        return "GET", workflow_path(frame, profile), None
    route = frame.get("http_post")
    if route not in ("/api/routines/action", "/api/cron/jobs", "/api/hermes/update", "/api/audio/transcribe",
                     "/api/git/review/stage", "/api/git/review/revert", "/api/git/review/commit"):
        raise ValueError("unsupported_request")
    params = dict(frame["params"])
    if route == "/api/cron/jobs" and params.get("routine_lifetime"):
        route = "/api/routines/create"
    if route in ("/api/routines/action", "/api/routines/create"):
        params.pop("profile", None)
    return "POST", route + "?" + urlencode({"profile": profile}), json.dumps(params).encode()


def workflow_reply(request_id, *, result=None, error=None, code=-32603):
    payload = {"error": {"code": code, "message": error}} if error else {"result": result}
    return {"jsonrpc": "2.0", "id": request_id, **payload}
