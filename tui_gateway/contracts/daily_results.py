"""What the work amounted to, day by day (``gateway/daily_results.py``)."""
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


class DailyResultProject(Result):
    # Absent for chats outside projects ("Other").
    id: str | None = None
    name: str
    results: list[DailyResult]


class DailyResultDay(Result):
    # The local date, ``YYYY-MM-DD``.
    day: str
    # "Today", "Yesterday", else "Tuesday, December 22".
    label: str
    summary: str
    # The day is being summarized; read again for the rest.
    pending: bool
    projects: list[DailyResultProject]


class ResultsDaysParams(ProfileParams):
    # Only days before this local date (a page's ``next``).
    before: str | None = None


class ResultsDaysResult(Result):
    days: list[DailyResultDay]
    next: str | None = None


canonical_method('results.days', params=ResultsDaysParams, result=ResultsDaysResult,
                 doc='Finished work grouped by local day and project, newest first, archived chats included.')
