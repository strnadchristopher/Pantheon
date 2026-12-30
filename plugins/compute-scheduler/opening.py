"""Whether agents may use a computer now: its weekly hours under the user's word, and how he reads that."""
from datetime import datetime
from zoneinfo import ZoneInfo

from . import store, windows


def clock(at, tz):
    return datetime.fromtimestamp(at, ZoneInfo(tz)).strftime('%a %b %-d, %-I:%M %p')


def is_open(db, host, now):
    free = store.free(db, host, now)
    return bool(free) and free[0].start <= now


def always(spans, now):
    """Open for as far ahead as anyone looks."""
    return bool(spans) and spans[0].end - now >= (windows.HORIZON_DAYS - 1) * 86400


def availability(db, host, now):
    """One sentence on whether agents may use this computer now, and until when."""
    said, spans = store.override(db, host['name'], now), store.free(db, host, now)
    if said and said['until'] is None:
        return f'{"Open" if said["available"] else "Closed"} to agents until further notice'
    if not spans:
        return 'No free hours set'
    if spans[0].start > now:
        return f'Closed to agents until {clock(spans[0].start, host["tz"])}'
    if always(spans, now):
        return 'Always open to agents'
    return f'Open to agents until {clock(spans[0].end, host["tz"])}'
