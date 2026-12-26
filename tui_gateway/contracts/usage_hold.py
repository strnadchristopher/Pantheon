"""The usage hold on a chat stopped by a spent subscription (``docs/usage-hold-contract.md``)."""
from __future__ import annotations

from typing import Literal

from .base import Payload, Result
from .common import ProfileParams
from .registry import canonical_method, event


class UsageHoldExhausted(Payload):
    route: str
    label: str
    model: str
    model_label: str


class UsageHoldOption(Payload):
    #: Opaque; send it back as is.
    id: str
    kind: Literal['switch', 'wait']
    label: str
    # ``switch`` only.
    route: str | None = None
    model: str | None = None
    model_label: str | None = None
    #: Usage left, 0 to 100; null when it cannot be read.
    remaining_pct: float | None = None
    #: ``wait`` only; null when the reset time is unknown.
    resets_at: float | None = None


class UsageHoldSelection(Payload):
    option_id: str
    kind: Literal['switch', 'wait']
    route: str | None = None
    label: str
    model: str | None = None
    model_label: str | None = None
    chosen_at: float


class UsageHoldResolution(Payload):
    outcome: Literal['continued', 'continued_in_new_chat', 'superseded', 'dismissed']
    resolved_by: Literal['choice', 'reset', 'new_message', 'model_change', 'dismiss']
    resolved_at: float
    route: str | None = None
    model: str | None = None
    model_label: str | None = None
    continued_session_id: str | None = None


class UsageHold(Payload):
    """The whole hold, never a patch. Replace a local one only with a higher ``revision``."""

    hold_id: str
    session_id: str
    revision: int
    state: Literal['offered', 'waiting', 'switching', 'resolved']
    reason: Literal['usage_limit']
    sentence: str
    exhausted: UsageHoldExhausted
    resets_at: float | None = None
    opened_at: float
    options: list[UsageHoldOption]
    selection: UsageHoldSelection | None = None
    phase: Literal['compacting', 'starting', 'new_chat'] | None = None
    error: str | None = None
    resolution: UsageHoldResolution | None = None


class UsageHoldChangedPayload(Payload):
    hold: UsageHold


event('usage_hold.changed', UsageHoldChangedPayload,
      doc="A chat's usage hold started, changed or cleared (state resolved).")


class UsageHoldGetParams(ProfileParams):
    session_id: str


class UsageHoldGetResult(Result):
    hold: UsageHold | None = None


canonical_method('usage_hold.get', params=UsageHoldGetParams, result=UsageHoldGetResult,
                 doc="The chat's open usage hold, else the latest resolved one, else null.")


class UsageHoldChooseParams(ProfileParams):
    session_id: str
    hold_id: str
    # An option's ``id``, or ``dismiss``.
    option_id: str
    expected_state: Literal['offered', 'waiting']
    # One UUID per tap, reused on every retry of that tap.
    request_id: str


class UsageHoldChooseResult(Result):
    outcome: Literal['accepted', 'already_chosen', 'already_resolved', 'option_unavailable']
    hold: UsageHold


canonical_method('usage_hold.choose', params=UsageHoldChooseParams, result=UsageHoldChooseResult,
                 doc='Choose what a held chat does; the reply follows the stored choice, not the work.')
