"""Desktop UI preferences stored with the connected profile, shared by every client."""

from .base import JsonValue, Result
from .common import ProfileParams
from .registry import method


class DesktopUiSettings(Result):
    settings: dict[str, JsonValue]
    revision: int


class DesktopUiSettingsSetParams(ProfileParams):
    settings: dict[str, JsonValue]
    base_revision: int | None = None


method(
    "desktop.ui_settings.get",
    params=ProfileParams,
    result=DesktopUiSettings,
    doc="Read the desktop UI settings stored on this profile.",
)
method(
    "desktop.ui_settings.set",
    params=DesktopUiSettingsSetParams,
    result=DesktopUiSettings,
    doc="Replace the desktop UI settings stored on this profile.",
)
