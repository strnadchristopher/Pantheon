"""What the work amounted to, day by day (``gateway/daily_results.py``)."""
from typing import Literal

from .base import Result
from .common import ProfileParams
from .registry import canonical_method


class DailyResult(Result):
    session_id: str
    title: str
    agent_name: str | None = None
    # One line; empty when nothing short can be said yet.
    outcome: str
    pr: int | None = None


class DailyAsk(Result):
    """One thing the person asked for that finished that day, with its threads."""
    id: str
    title: str
    # Their own words, and when; absent for a chat of their own.
    asked: str | None
    asked_at: float | None
    kind: Literal['new', 'better', 'fix', 'answer'] | None
    line: str
    # How to use or see it; empty when there is nothing to do.
    how: str
    state: Literal['review', 'done']
    results: list[DailyResult]


class DailyOpenAsk(Result):
    title: str
    asked: str | None
    asked_at: float
    session_id: str
    project_id: str | None
    project_name: str | None


class DailyResultProject(Result):
    # Absent for chats outside projects ("Other").
    id: str | None = None
    name: str
    results: list[DailyResult]
    # With ``work: true``, in place of ``results``.
    asks: list[DailyAsk] | None = None


class DailyResultDay(Result):
    # The local date, ``YYYY-MM-DD``.
    day: str
    # "Today", "Yesterday", else "Tuesday, December 22".
    label: str
    summary: str
    # The day is being summarized; read again for the rest.
    pending: bool
    projects: list[DailyResultProject]
    # With ``work: true``: what was asked that day and is still not finished, and the day's counts.
    open: list[DailyOpenAsk] | None = None
    asked: int | None = None
    shipped: int | None = None


class ResultsDaysParams(ProfileParams):
    # Only days before this local date (a page's ``next``).
    before: str | None = None
    # Group each day by what was asked (``work`` in ``gateway.ready`` ``features``).
    work: bool = False


class ResultsDaysResult(Result):
    days: list[DailyResultDay]
    next: str | None = None


canonical_method('results.days', params=ResultsDaysParams, result=ResultsDaysResult,
                 doc='Finished work grouped by local day and project, newest first, archived chats included.')
