"""Native plugin requests: mirror Electron's namespace and owning-profile fence.

This module is embedded before workflow_routes.py in the private pipe program.
It has no I/O and does not load plugin source or credentials.
"""
import json
import re
from urllib.parse import parse_qsl, unquote, urlencode, urlsplit


def native_plugin_request(frame, profile, profile_id):
    request = frame["native_plugin"]
    plugin = request.get("plugin")
    scope = request.get("scope", {})
    if scope.get("profile") != profile_id:
        raise ValueError("profile_scope_mismatch")
    if not isinstance(plugin, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}", plugin) or ".." in plugin:
        raise ValueError("invalid_plugin_id")
    timeout = request.get("timeout_secs", 30)
    if not isinstance(timeout, int) or isinstance(timeout, bool) or not 1 <= timeout <= 180:
        raise ValueError("invalid_plugin_timeout")
    route = request.get("route", {})
    if route.get("kind") == "python":
        body = json.dumps(route.get("body"), allow_nan=False).encode()
        if len(body) > 512 * 1024:
            raise ValueError("plugin_body_too_large")
        return "POST", f"/api/native-plugins/{plugin}/call?{urlencode({'profile': profile})}", body
    if route.get("kind") == "quota":
        if plugin != "quota" or not isinstance(route.get("refresh"), bool):
            raise ValueError("plugin_capability_denied")
        argv = ["--profile", profile, "quota"]
        argv += ["refresh"] if route["refresh"] else ["status", "--json", "--cached"]
        return {"jsonrpc": "2.0", "id": frame["id"], "method": "cli.exec",
                "params": {"argv": argv, "timeout": timeout}}
    path, verb = route.get("path"), route.get("verb")
    if route.get("kind") != "rest" or verb not in ("GET", "PUT", "POST", "DELETE"):
        raise ValueError("invalid_plugin_request")
    if not isinstance(path, str) or not path.startswith("/") or path.startswith("//") or len(path) > 2048 or any(c in path for c in "#\\"):
        raise ValueError("invalid_plugin_path")
    url = urlsplit(path)
    for segment in url.path.split("/"):
        # unquote(errors='strict') catches invalid UTF-8; validate every percent
        # escape too, since unquote otherwise tolerates a stray percent.
        if re.search(r"%(?![0-9A-Fa-f]{2})", segment):
            raise ValueError("invalid_plugin_path")
        decoded = unquote(segment, errors="strict")
        if decoded in (".", "..") or any(c in decoded for c in "/\\%"):
            raise ValueError("invalid_plugin_path")
    params = parse_qsl(url.query, keep_blank_values=True)
    if any(k in ("profile", "connectionId", "connection_id") for k, _ in params):
        raise ValueError("plugin_cannot_select_scope")
    params.append(("profile", profile))
    path = f"/api/plugins/{plugin}{url.path}?{urlencode(params)}"
    body = None if verb == "GET" else json.dumps(route.get("body")).encode()
    if body and len(body) > 32 * 1024:
        raise ValueError("plugin_body_too_large")
    return verb, path, body
