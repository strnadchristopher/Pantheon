"""Ownership of completion publication for tracked background processes."""

from __future__ import annotations

from enum import Enum, auto
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from terminal_backends.process_registry import ProcessSession


class ProcessPublication(Enum):
    UNCLAIMED = auto()
    PUBLISHING = auto()
    PUBLISHED = auto()


_PUBLICATION_TRANSITIONS = {
    ProcessPublication.UNCLAIMED: {ProcessPublication.PUBLISHING},
    ProcessPublication.PUBLISHING: {ProcessPublication.PUBLISHED},
    ProcessPublication.PUBLISHED: set(),
}


def transition_process_publication(current: ProcessPublication, target: ProcessPublication) -> ProcessPublication:
    if target not in _PUBLICATION_TRANSITIONS[current]:
        raise ValueError(f"Invalid process publication transition: {current.name} -> {target.name}")
    return target


def claim_publication(session: ProcessSession) -> None:
    """Claim under the registry lock. Retry a failed persistence attempt under the same claim."""
    if session._publication is ProcessPublication.UNCLAIMED:
        session._publication = transition_process_publication(session._publication, ProcessPublication.PUBLISHING)


def release_publication(session: ProcessSession, claimed: bool) -> None:
    """Release waiters after the owner has queued the notice or failed to publish.

    A duplicate finisher leaves the event to the owner. A session that was
    never claimed can settle without publishing a notice. Hold the registry lock.
    """
    if claimed:
        session._publication = transition_process_publication(session._publication, ProcessPublication.PUBLISHED)
    if claimed or session._publication is ProcessPublication.UNCLAIMED:
        session._completion_event.set()
