"""What is new in Pantheon (``gateway/changes.py``), for the Updates page and the phone's What's New."""
from typing import Literal

from .base import Result
from .common import ProfileParams
from .registry import canonical_method


class Change(Result):
    id: str
    # The local date it shipped, ``YYYY-MM-DD``.
    day: str
    # That day as it reads: "Today", "Yesterday", else "Tuesday, December 22".
    label: str
    title: str
    kind: Literal['new', 'better', 'fix']
    # Everywhere, Desktop, iPhone.
    where: str
    what: str
    # How to see or use it; empty when there is nothing to do.
    how: str


class ChangesListParams(ProfileParams):
    pass


class ChangesListResult(Result):
    # This build's whole history, newest day first.
    changes: list[Change]
    # What updating would bring.
    pending: list[Change]


canonical_method('changes.list', params=ChangesListParams, result=ChangesListResult,
                 doc="Everything that changed for the person in Pantheon, and what the next update brings.")
