"""A routine's schedule in plain words: "Weekdays at 9:00 AM", "Every 30 minutes", "Once on Dec 21 at 8:00 AM".

Reads the stored ``schedule_display`` (``every 30m``, a five-field cron expression, ``once at …``). Anything it
does not recognise is returned unchanged: a correct technical schedule beats a wrong friendly one.
"""
from __future__ import annotations

import re
from datetime import datetime

_DAYS = ('Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday')
_INTERVAL = re.compile(r'^(?:every\s+)?(\d+)\s*(m|min|mins|minutes?|h|hr|hrs|hours?|d|days?)$', re.IGNORECASE)


def _clock(hour: int, minute: int) -> str:
    suffix = 'AM' if hour < 12 else 'PM'
    return f'{hour % 12 or 12}:{minute:02d} {suffix}'


def _plural(count: int, unit: str) -> str:
    return f'Every {unit}' if count == 1 else f'Every {count} {unit}s'


def _ordinal(day: int) -> str:
    suffix = 'th' if 10 <= day % 100 <= 20 else {1: 'st', 2: 'nd', 3: 'rd'}.get(day % 10, 'th')
    return f'{day}{suffix}'


def _days(field: str) -> str | None:
    if field in ('*', '?'):
        return 'Every day'
    if field in ('1-5', 'MON-FRI', 'mon-fri'):
        return 'Weekdays'
    if field in ('0,6', '6,0', 'SAT,SUN', 'sat,sun', '6-7'):
        return 'Weekends'
    names = []
    for part in field.split(','):
        if not part.isdigit() or int(part) > 7:
            return None
        names.append(_DAYS[int(part) % 7])
    if len(names) == 1:
        return f'Every {names[0]}'
    return 'Every ' + ', '.join(names[:-1]) + ' and ' + names[-1]


def _cron(expr: str) -> str | None:
    fields = expr.split()
    if len(fields) != 5:
        return None
    minute, hour, dom, month, dow = fields
    if month != '*':
        return None
    if dom == '*' and dow == '*' and hour == '*':
        if minute.startswith('*/') and minute[2:].isdigit():
            return _plural(int(minute[2:]), 'minute')
        if minute.isdigit():
            return 'Every hour' if minute == '0' else f'Every hour at :{int(minute):02d}'
        if minute == '*':
            return 'Every minute'
    if dom == '*' and dow == '*' and hour.startswith('*/') and hour[2:].isdigit() and minute.isdigit():
        return _plural(int(hour[2:]), 'hour')
    if not (minute.isdigit() and hour.isdigit()):
        return None
    at = _clock(int(hour), int(minute))
    if dom != '*':
        if dom.isdigit() and dow == '*':
            return f'Monthly on the {_ordinal(int(dom))} at {at}'
        return None
    days = _days(dow)
    return f'{days} at {at}' if days else None


def _once(text: str) -> str | None:
    rest = text[len('once at '):].strip()
    try:
        moment = datetime.fromisoformat(rest)
    except ValueError:
        return None
    return f"Once on {moment.strftime('%b')} {moment.day} at {_clock(moment.hour, moment.minute)}"


def describe(display: str | None) -> str:
    text = ' '.join(str(display or '').split())
    if not text:
        return 'No schedule'
    lowered = text.lower()
    if (match := _INTERVAL.match(lowered)) is not None:
        count, unit = int(match.group(1)), match.group(2)[0]
        if unit == 'm' and count % 60 == 0 and count >= 60:
            count, unit = count // 60, 'h'
        if unit == 'h' and count % 24 == 0 and count >= 24:
            count, unit = count // 24, 'd'
        return _plural(count, {'m': 'minute', 'h': 'hour', 'd': 'day'}[unit])
    if lowered.startswith('once at '):
        return _once(text) or text
    if lowered.startswith('once in '):
        return 'Once, in ' + text[len('once in '):]
    return _cron(text) or text
