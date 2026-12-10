"""Data-only native UI declarations advertised by plugins.manage, without plugin imports."""
from typing import Literal

from .base import Result
from .common import OpenModel


class NativeUIOpen(OpenModel):
    surface: str
    pane: bool = False
    recent_resource: bool = False


class NativeUIDock(OpenModel):
    preference: str
    default: bool = False


class NativeUIContribution(OpenModel):
    # The manifest owns extensible metadata; the fields used by the host stay typed.
    id: str
    title: str
    area: Literal["Directive", "Page", "Pane", "Command", "Settings", "Status", "SessionRow"]
    open: NativeUIOpen | None = None
    dock: NativeUIDock | None = None


class NativeUIRoute(OpenModel):
    verb: str
    path: str


class NativeUIDescriptor(Result):
    version: Literal[1]
    id: str
    name: str
    contributions: list[NativeUIContribution]
    poll_interval: int | None = None
    routes: list[NativeUIRoute]
    entry: str
