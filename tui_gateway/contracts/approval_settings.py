"""Settings → Approvals: what the approval gate reads from this profile's config, and the page's edits.

The mode is written with ``config.set approvals.mode``. Protection of agent-instruction files is read-only here.
"""
from typing import Literal

from .base import Result
from .common import ProfileParams
from .registry import canonical_method


class ApprovalSettingsResult(Result):
    mode: Literal['manual', 'smart', 'off']
    timeout_s: int
    # What "Always allow" answers (and hand edits of ``command_allowlist``) let through.
    always_allowed: list[str]
    # Writes to AGENTS.md, CLAUDE.md and the like ask in every mode; ``protected_extra`` adds names to them.
    protected_files: bool
    protected_extra: list[str]
    # This gateway was started with --yolo: ordinary commands never ask, whatever the mode.
    started_with_yolo: bool
    # Fields an administrator pinned: mode, timeout_s, always_allowed.
    managed: list[str]


class ApprovalSettingsUpdateParams(ProfileParams):
    timeout_s: int | None = None
    revoke: str | None = None


canonical_method('approvals.settings', params=ProfileParams, result=ApprovalSettingsResult,
                 doc="Read this profile's approval settings.")
canonical_method('approvals.settings.update', params=ApprovalSettingsUpdateParams, result=ApprovalSettingsResult,
                 doc='Set the time to answer, or remove one always-allowed entry; applies from the next command.')
