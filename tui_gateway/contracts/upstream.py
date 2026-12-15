"""Canonical Updates briefing and review commands."""

from typing import Literal

from hermes_cli.upstream.ledger import State

from .base import Result
from .common import ProfileParams
from .registry import canonical_method


class UpstreamGroup(Result):
    id: str
    title: str
    category: Literal[State.RECOMMENDED, State.CONSIDER, State.CONFLICTS]
    why: str
    files: list[str]
    conflict: bool
    state: State
    reason: str
    pantheon_commit: str | None
    #: The Pantheon commit the scan's conflict check ran against.
    base: str = ""
    #: Paths the dry cherry-pick left unmerged; ``None`` when the scan did not record them.
    conflict_files: list[str] | None = None
    #: A take's review branch and the focused test commands that passed there (``[]``: no
    #: matching suite ran); ``None`` when not recorded.
    review_branch: str | None = None
    checks: list[str] | None = None


class UpstreamStatus(Result):
    session_id: str | None = None
    count: int
    scanned_at: str | None
    groups: list[UpstreamGroup]
    #: The scanned checkout's HEAD now; a group whose ``base`` differs was checked against an
    #: older tree. ``None`` when it could not be read.
    head: str | None = None


class UpstreamAction(ProfileParams):
    group: str
    action: Literal["take", "skip"]
    reason: str = ""


class UpdatesSession(Result):
    session_id: str


canonical_method("upstream.status", params=ProfileParams, result=UpstreamStatus, doc="Read the profile's upstream briefing.")
canonical_method("upstream.decide", params=UpstreamAction, result=UpstreamStatus, doc="Take or skip a group and return the updated briefing.")
canonical_method("upstream.open", params=ProfileParams, result=UpdatesSession, doc="Open the profile's dedicated Updates chat.")
