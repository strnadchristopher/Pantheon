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


class HelperModel(Result):
    provider: str
    model: str


class HelperOption(Result):
    provider: str
    model: str
    label: str


class HelperOptions(Result):
    """``agent/helper_model.py::options``: the setting, what Automatic resolves to now, the choices."""

    current: HelperModel
    effective: HelperModel | None = None
    options: list[HelperOption]


class HelperSetParams(ProfileParams):
    #: ``auto`` (model ``""``) follows availability; else a Claude seat or ``fork-openai``.
    provider: str
    model: str


method("helper.options", params=ProfileParams, result=HelperOptions,
       doc="The desktop helper model (Auto routing, project detection, prompt enhancement) and its choices.")
method("helper.set", params=HelperSetParams, result=HelperOptions,
       doc="Choose the desktop helper model; provider 'auto' follows quota availability.")
