"""The scoped HTTP requests supported by the private GPUI pipe."""
import json
from urllib.parse import quote, urlencode

# Settings → Voice: the profile's speech-to-text rows, and a pick written the way `pantheon tools` writes it.
STT_CONFIG = "/api/tools/toolsets/stt/config"
STT_PICK = "/api/tools/toolsets/stt/provider"
# Settings → Credentials: the profile's API keys. Each request carries exactly these string fields.
ENV_ROUTES = {("http_get", "/api/env"): set(), ("http_put", "/api/env"): {"key", "value"},
              ("http_delete", "/api/env"): {"key"}, ("http_post", "/api/env/reveal"): {"key"}}


def workflow_path(frame, profile):
    route = frame["http_get"]
    params = dict(frame["params"])
    if route == "/api/sessions/{session_id}/messages":
        session_id = params.pop("session_id")
        route = f"/api/sessions/{quote(session_id, safe='')}/messages"
    elif route not in ("/api/profiles/sessions", "/api/cron/jobs", "/api/routines", "/api/hermes/fork-runtime/check",
                       "/api/git/status", "/api/git/review/list", "/api/git/file-diff",
                       "/api/fs/read-text", "/api/fs/read-data-url", STT_CONFIG):
        raise ValueError("unsupported_request")
    return f"{route}?{urlencode({**params, 'profile': profile})}"


def env_request(frame, profile):
    """An API-key request as (method, path, body), or None when the frame isn't one."""
    for (verb, route), fields in ENV_ROUTES.items():
        if frame.get(verb) == route:
            params = frame["params"]
            if set(params) != fields or not all(isinstance(value, str) for value in params.values()):
                raise ValueError("unsupported_request")
            body = json.dumps(params).encode() if fields else None
            return verb.removeprefix("http_").upper(), f"{route}?{urlencode({'profile': profile})}", body
    return None


def workflow_request(frame, profile):
    if (env := env_request(frame, profile)) is not None:
        return env
    if "http_get" in frame:
        return "GET", workflow_path(frame, profile), None
    if "http_put" in frame:
        params = dict(frame["params"])
        if frame["http_put"] != STT_PICK or set(params) != {"provider"} or not isinstance(params["provider"], str):
            raise ValueError("unsupported_request")
        return "PUT", STT_PICK + "?" + urlencode({"profile": profile}), json.dumps(params).encode()
    route = frame.get("http_post")
    if route not in ("/api/routines/action", "/api/cron/jobs", "/api/audio/transcribe", "/api/hermes/fork-runtime/update",
                     "/api/hermes/fork-runtime/stage",
                     "/api/git/review/stage", "/api/git/review/revert", "/api/git/review/commit"):
        raise ValueError("unsupported_request")
    params = dict(frame["params"])
    if route == "/api/cron/jobs" and params.get("routine_lifetime"):
        route = "/api/routines/create"
    if route in ("/api/routines/action", "/api/routines/create", "/api/hermes/fork-runtime/update",
                 "/api/hermes/fork-runtime/stage"):
        params.pop("profile", None)
    return "POST", route + "?" + urlencode({"profile": profile}), json.dumps(params).encode()


def workflow_reply(request_id, *, result=None, error=None, code=-32603):
    payload = {"error": {"code": code, "message": error}} if error else {"result": result}
    return {"jsonrpc": "2.0", "id": request_id, **payload}
