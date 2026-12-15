"""Platform adapters for messaging integrations (receive, send, auth, media)."""

from importlib import import_module

# Keep package import light (e.g. ``gateway.platforms._shared``) without pulling
# in ``base.py`` and its heavy adapter dependencies on cold startup.
_EXPORTS = {
    "BasePlatformAdapter": ".base",
    "SendResult": ".base",
    "MessageEvent": ".event",
}

__all__ = list(_EXPORTS)


def __getattr__(name):
    module = _EXPORTS.get(name)
    if module is None:
        raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
    return getattr(import_module(module, __name__), name)
