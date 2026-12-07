"""The read-only HTTP requests supported by the private GPUI pipe."""
from urllib.parse import quote, urlencode


def workflow_path(frame, profile):
    route = frame["http_get"]
    params = dict(frame["params"])
    if route == "/api/sessions/{session_id}/messages":
        session_id = params.pop("session_id")
        route = f"/api/sessions/{quote(session_id, safe='')}/messages"
    elif route not in ("/api/profiles/sessions", "/api/cron/jobs"):
        raise ValueError("unsupported_request")
    return f"{route}?{urlencode({**params, 'profile': profile})}"


def workflow_reply(request_id, *, result=None, error=None, code=-32603):
    payload = {"error": {"code": code, "message": error}} if error else {"result": result}
    return {"jsonrpc": "2.0", "id": request_id, **payload}
