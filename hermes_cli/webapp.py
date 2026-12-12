"""Renderer plumbing for the browser-hosted Webapp.

The browser surface shares Hermes' hardened dashboard server. This module owns
only the separate renderer artifact and the one-way handoff into that server;
it never creates a second HTTP/WebSocket stack. The renderer was the Electron
client's, built from its sources; Pantheon removed that client, so it builds no
renderer. A prebuilt bundle is served when one is supplied (``HERMES_WEBAPP_DIST``
or ``hermes_cli/webapp_dist``); otherwise the listener reports the Webapp page
unavailable while every API and WebSocket route it carries keeps working.
"""

from __future__ import annotations

import os
from pathlib import Path

# A bundle carrying this file is out of date: the gateways serving it report the Webapp unavailable
# instead of serving it against a newer backend.
STALE_MARKER = ".hermes-stale"
# A packaged bundle (the Nix package), like HERMES_WEB_DIST for the dashboard: the packager
# builds it, so Hermes serves it as it is and never builds or marks it.
DIST_ENV = "HERMES_WEBAPP_DIST"


class WebappBuildError(RuntimeError):
    """The browser-hosted Desktop renderer could not be prepared."""


def packaged_webapp_dist() -> Path | None:
    """The bundle :data:`DIST_ENV` names, or None when Hermes builds its own."""
    value = os.environ.get(DIST_ENV)
    return Path(value).expanduser() if value else None


def webapp_dist_dir(project_root: Path) -> Path:
    return packaged_webapp_dist() or project_root / "hermes_cli" / "webapp_dist"


def webapp_bundle_stale(dist: Path) -> bool:
    """Whether the bundle in *dist* is marked out of date (:data:`STALE_MARKER`)."""
    return (Path(dist) / STALE_MARKER).is_file()


def prepare_webapp_renderer(
    project_root: Path,
    *,
    force: bool = False,
    skip_build: bool = False,
    explicit: bool = False,
) -> Path:
    """Return the prebuilt browser renderer, or raise :class:`WebappBuildError` when there is none.

    Pantheon builds no renderer (it was the removed Electron client's), so ``skip_build`` and
    ``explicit`` change nothing and ``force`` (a rebuild) is refused.
    """
    del skip_build, explicit
    dist = webapp_dist_dir(Path(project_root).resolve())
    source = DIST_ENV if packaged_webapp_dist() is not None else "this install"
    if not (dist / "index.html").is_file():
        raise WebappBuildError(
            f"No Webapp renderer at {dist}: Pantheon does not build one (it was the removed Electron "
            f"client's renderer). Set {DIST_ENV} to a prebuilt bundle to serve it.")
    if force:
        raise WebappBuildError(f"The Webapp renderer at {dist} comes from {source} and cannot be rebuilt here")
    if webapp_bundle_stale(dist):
        raise WebappBuildError(f"The Webapp renderer at {dist} is marked out of date")
    print(f"→ Using Hermes Webapp renderer from {source}: {dist}")
    return dist
