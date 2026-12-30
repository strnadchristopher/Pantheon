"""When a host is free, and whether a job fits. Pure functions of ``now`` (epoch seconds).

Hours are written the way a person says them: ``Sun-Fri 02:00-16:00``, several joined with ``;``, or ``always``.
A range whose end is not after its start runs into the next day. The clock times are the host's own wall clock; the
lengths are real time, so a window that crosses a daylight-saving change is an hour longer or shorter."""
from datetime import date, datetime, timedelta
import re
from typing import NamedTuple
from zoneinfo import ZoneInfo

DAYS = ('mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun')
HORIZON_DAYS = 9
CHECKPOINT_SECONDS = 600  # the least a job that can stop and resume is started for
_RANGE = re.compile(r'([a-z]{3})(?:\s*-\s*([a-z]{3}))?\s+(\d{1,2}):(\d{2})\s*-\s*(\d{1,2}):(\d{2})')


class Span(NamedTuple):
    start: float
    end: float


def parse(hours):
    """``[(weekdays, start minute, end minute)]``, or None for ``always``."""
    text = ' '.join(str(hours or '').lower().split())
    if text == 'always':
        return None
    ranges = []
    for part in filter(None, (part.strip() for part in text.split(';'))):
        match = _RANGE.fullmatch(part)
        if match is None or match[1] not in DAYS or (match[2] or match[1]) not in DAYS:
            raise ValueError(f'"{part}" is not a time range. Write it like: Sun-Fri 02:00-16:00')
        first, last = DAYS.index(match[1]), DAYS.index(match[2] or match[1])
        start, end = int(match[3]) * 60 + int(match[4]), int(match[5]) * 60 + int(match[6])
        if start >= 1440 or end > 1440 or int(match[4]) > 59 or int(match[6]) > 59 or start == end:
            raise ValueError(f'"{part}" has a time that does not exist. Use 00:00 to 24:00')
        ranges.append((frozenset((first + step) % 7 for step in range((last - first) % 7 + 1)), start, end))
    if not ranges:
        raise ValueError('Give at least one time range, or: always')
    return ranges


def _at(day, minute, zone):
    day += timedelta(days=minute // 1440)
    return datetime(day.year, day.month, day.day, minute % 1440 // 60, minute % 60, tzinfo=zone).timestamp()


def spans(hours, tz, now):
    """The free spans that end after ``now``, merged and in order, for the next days."""
    ranges = parse(hours)
    if ranges is None:
        return [Span(now, now + HORIZON_DAYS * 86400)]
    zone, found = ZoneInfo(tz), []
    today: date = datetime.fromtimestamp(now, zone).date()
    for offset in range(-1, HORIZON_DAYS):
        day = today + timedelta(days=offset)
        for days, start, end in ranges:
            if day.weekday() in days:
                found.append(Span(_at(day, start, zone), _at(day, end if end > start else end + 1440, zone)))
    merged = []
    for span in sorted(found):
        if merged and span.start <= merged[-1].end:
            merged[-1] = Span(merged[-1].start, max(merged[-1].end, span.end))
        else:
            merged.append(span)
    return [span for span in merged if span.end > now]


def overridden(free, now, *, available, until):
    """``free`` with the person's override laid over it: open or closed from now ``until`` then, None for no end."""
    last = now + HORIZON_DAYS * 86400 if until is None else until
    if not available:
        return [] if until is None else [Span(max(span.start, last), span.end) for span in free if span.end > last]
    joined = [span for span in free if span.start <= last]
    opened = Span(min([now, *(span.start for span in joined)]), max([last, *(span.end for span in joined)]))
    return [opened, *(span for span in free if span.start > last)]


class Plan(NamedTuple):
    fits: bool           # in the current free span, or in the next one when the host is not free now
    at: float | None     # the earliest start that fits; None when no span in the horizon does
    until: float | None  # when that span closes


def plan(free, now, *, seconds, checkpoint=False, deadline=None):
    """A job starts only where it can finish, unless it can stop and resume. A deadline bounds the finish."""
    need = min(seconds, CHECKPOINT_SECONDS) if checkpoint else seconds
    for index, span in enumerate(free):
        start = max(now, span.start)
        if deadline is not None and start + seconds > deadline:
            break
        if span.end - start >= need:
            return Plan(index == 0, start, span.end)
    return Plan(False, None, None)
