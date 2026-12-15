"""A project's decision ledger on the canonical session authority (``hermes_cli/project_decisions.py``)."""
from typing import Literal

from .base import Result
from .common import ProfileParams
from .registry import canonical_method


class ProjectDecision(Result):
    id: str
    project_id: str
    decision: str
    rationale: str
    revision: int
    # Epoch seconds.
    created_at: int
    updated_at: int
    dismissed_at: int | None = None


class DecisionsListParams(ProfileParams):
    project_id: str
    include_dismissed: bool = False


class DecisionsListResult(Result):
    decisions: list[ProjectDecision]


class DecisionSaveParams(ProfileParams):
    project_id: str
    id: str
    decision: str
    rationale: str = ''
    # Absent: record a new decision under ``id``. Present: correct the active decision at this revision.
    revision: int = 0


class DecisionActParams(ProfileParams):
    project_id: str
    id: str
    revision: int
    action: Literal['dismiss', 'restore']


class DecisionResult(Result):
    decision: ProjectDecision


canonical_method('projects.decisions.list', params=DecisionsListParams, result=DecisionsListResult,
                 doc="A project's recorded decisions, most recently changed first; dismissed ones on request.")
canonical_method('projects.decisions.save', params=DecisionSaveParams, result=DecisionResult,
                 doc='Record a decision with its rationale, or correct an active one at its revision.')
canonical_method('projects.decisions.act', params=DecisionActParams, result=DecisionResult,
                 doc='Dismiss a decision, or restore a dismissed one. Repeating the current state is a no-op.')
