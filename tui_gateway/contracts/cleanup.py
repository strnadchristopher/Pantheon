"""Profile-bound cleanup controls for desktop Settings."""

from typing import Literal

from pydantic import StrictBool, StrictInt, StrictStr

from .base import Result
from .common import ProfileParams
from .registry import method


class CleanupSettings(Result):
    enabled: StrictBool
    retain_days: StrictInt
    scratch_days: StrictInt
    warn_mib: StrictInt
    act_mib: StrictInt
    critical_mib: StrictInt
    worktree_roots: list[StrictStr]
    rebuildable: list[StrictStr]
    merged_grace_hours: StrictInt
    worktree_days: StrictInt


class CleanupUpdateParams(ProfileParams):
    enabled: StrictBool | None = None
    warn_mib: StrictInt | None = None
    act_mib: StrictInt | None = None
    critical_mib: StrictInt | None = None


class CleanupLastRun(Result):
    at: str
    source: str
    bytes_freed: int
    removed: int
    errors: int


class CleanupDiskState(Result):
    level: Literal["warn", "act", "critical"]
    path: str
    free_bytes: int
    message: str


class CleanupStatus(Result):
    settings: CleanupSettings
    last_run: CleanupLastRun | None
    disk: CleanupDiskState | None


method("cleanup.status", params=ProfileParams, result=CleanupStatus, doc="Read profile cleanup state.")
method("cleanup.configure", params=CleanupUpdateParams, result=CleanupStatus, doc="Save a validated cleanup setting change.")
method("cleanup.run", params=ProfileParams, result=CleanupStatus, doc="Apply cleanup retention and return the completed run.")
