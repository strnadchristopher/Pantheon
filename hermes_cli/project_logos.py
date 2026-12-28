"""A project's logo: ``<home>/project-logos/<project id>.png``, beside that profile's ``projects.db``.

The file is Hermes's own copy, so a logo outlives the picture it was made from. The project row holds
only ``icon = "logo:<hash>"``: project rows travel in lists and prompts, where the bytes do not belong,
and the hash tells a client when the copy it holds is stale. Clients crop and shrink before sending.
"""

from __future__ import annotations

import base64
import binascii
import hashlib
from pathlib import Path

from hermes_cli.projects_db import projects_db_path
from utils import atomic_write_bytes

ICON_PREFIX = "logo:"
MAX_BYTES = 256 * 1024
_PNG_MAGIC = b"\x89PNG\r\n\x1a\n"


def logo_path(project_id: str) -> Path:
    """Where a stored project's logo lives. ``project_id`` is one the database answered, never raw input."""
    return projects_db_path().parent / "project-logos" / f"{project_id}.png"


def save_logo(project_id: str, data: str) -> str:
    """Store base64 PNG ``data`` and return the ``icon`` value that names it. ``ValueError`` when refused."""
    try:
        blob = base64.b64decode(data, validate=True)
    except (binascii.Error, ValueError):
        raise ValueError("logo is not valid base64") from None
    if len(blob) > MAX_BYTES:
        raise ValueError(f"logo is too large ({len(blob)} bytes; max {MAX_BYTES})")
    if not blob.startswith(_PNG_MAGIC):
        raise ValueError("logo must be a PNG")
    path = logo_path(project_id)
    path.parent.mkdir(parents=True, exist_ok=True)
    atomic_write_bytes(path, blob)
    return ICON_PREFIX + hashlib.sha256(blob).hexdigest()[:12]


def read_logo(project_id: str) -> str | None:
    """The stored logo as base64, or None when there is none."""
    try:
        return base64.b64encode(logo_path(project_id).read_bytes()).decode("ascii")
    except FileNotFoundError:
        return None


def remove_logo(project_id: str) -> None:
    logo_path(project_id).unlink(missing_ok=True)
