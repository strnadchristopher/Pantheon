"""Desktop UI settings: one JSON document per profile under HERMES_HOME/desktop/."""

import json
import os
import threading

from .method_ctx import HandlerRegistry, bind_module

_registry = HandlerRegistry()
method = _registry.method
_profile_scoped = _registry.profile_scoped
_DESKTOP_UI_LOCK = threading.Lock()
_DESKTOP_UI_MAX_BYTES = 64 * 1024


def _desktop_ui_path():
    from hermes_constants import get_hermes_home

    return get_hermes_home() / "desktop" / "ui-settings.json"


def _desktop_ui_read():
    try:
        doc = json.loads(_desktop_ui_path().read_text(encoding="utf-8"))
        return dict(doc.get("settings") or {}), int(doc.get("revision") or 0)
    except (OSError, ValueError, TypeError):
        return {}, 0


@method("desktop.ui_settings.get")
@_profile_scoped
def _(rid, params):
    settings, revision = _desktop_ui_read()
    return _ok(rid, {"settings": settings, "revision": revision})


@method("desktop.ui_settings.set")
@_profile_scoped
def _(rid, params):
    import tempfile

    settings = params.get("settings")
    if not isinstance(settings, dict):
        return _err(rid, 4002, "settings must be an object")
    body = json.dumps(settings, separators=(",", ":"))
    if len(body.encode()) > _DESKTOP_UI_MAX_BYTES:
        return _err(rid, 4002, "settings too large")
    with _DESKTOP_UI_LOCK:
        current, revision = _desktop_ui_read()
        base = params.get("base_revision")
        if base is not None and base != revision:
            return _ok(rid, {"settings": current, "revision": revision})
        path = _desktop_ui_path()
        path.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".ui-settings.")
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                json.dump({"settings": settings, "revision": revision + 1}, fh)
            os.replace(tmp, path)
        except BaseException:
            try:
                os.unlink(tmp)
            except OSError:
                pass
            raise
    return _ok(rid, {"settings": settings, "revision": revision + 1})


def register(server):
    bind_module(globals(), server, skip=("_",))
