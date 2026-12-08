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


class UpstreamStatus(Result):
    session_id: str | None = None
    count: int
    scanned_at: str | None
    groups: list[UpstreamGroup]


class UpstreamAction(ProfileParams):
    group: str
    action: Literal["take", "skip"]
    reason: str = ""


class UpdatesSession(Result):
    session_id: str


canonical_method("upstream.status", params=ProfileParams, result=UpstreamStatus, doc="Read the profile's upstream briefing.")
canonical_method("upstream.decide", params=UpstreamAction, result=UpstreamStatus, doc="Take or skip a group and return the updated briefing.")
canonical_method("upstream.open", params=ProfileParams, result=UpdatesSession, doc="Open the profile's dedicated Updates chat.")
