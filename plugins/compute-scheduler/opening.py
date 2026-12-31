"""Whether agents may use a computer now: its weekly hours under the user's word, and how he reads that."""
from datetime import datetime
from zoneinfo import ZoneInfo

from . import reservations, store, windows


def clock(at, tz):
    return datetime.fromtimestamp(at, ZoneInfo(tz)).strftime('%a %b %-d, %-I:%M %p')


def is_open(db, host, now):
    free = store.free(db, host, now)
    return bool(free) and free[0].start <= now


def always(spans, now):
    """Open for as far ahead as anyone looks."""
    return bool(spans) and spans[0].end - now >= (windows.HORIZON_DAYS - 1) * 86400


def why_closed(db, host, now):
    """What closed this computer, for the history of a job it stopped or kept waiting."""
    said = store.override(db, host['name'], now)
    if said and not said['available']:
        return f'the user closed {host["name"]}'
    held = store.reservation(db, host['name'], now)
    return f'{host["name"]} is {reservations.sentence(held, host["tz"])}' if held else 'the free hours ended'


def availability(db, host, now):
    """One sentence on whether agents may use this computer now, and until when."""
    said, spans = store.override(db, host['name'], now), store.free(db, host, now)
    if said and said['until'] is None and (not said['available'] or always(spans, now)):
        return f'{"Open" if said["available"] else "Closed"} to agents until further notice'
    if not (said and not said['available']) and (held := store.reservation(db, host['name'], now)):
        why = reservations.sentence(held, host['tz'])
        return why[0].upper() + why[1:]
    if not spans:
        return 'No free hours set'
    if spans[0].start > now:
        return f'Closed to agents until {clock(spans[0].start, host["tz"])}'
    if always(spans, now):
        return 'Always open to agents'
    return f'Open to agents until {clock(spans[0].end, host["tz"])}'
