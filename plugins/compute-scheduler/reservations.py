"""Times a Project Manager or the main agent keeps every agent off a computer, for a benchmark say.

A reservation only ever closes, always ends by itself, and yields to what the user says after it was made. Standard
library only: scripts/host-open and scripts/host-reserve load this file by path, beside a gateway of any release."""
from datetime import datetime
from zoneinfo import ZoneInfo

MOST_SECONDS = 12 * 3600
SCHEMA = ('CREATE TABLE IF NOT EXISTS reservations (id INTEGER PRIMARY KEY, host TEXT NOT NULL, start REAL NOT NULL, '
          'until REAL NOT NULL, who TEXT NOT NULL, why TEXT NOT NULL, at REAL NOT NULL)')


def add(db, host, now, *, start, until, who, why):
    start, who, why = max(start, now), ' '.join(who.split()), ' '.join(why.split())
    if not who or not why:
        raise ValueError('say who reserves it and why: a refused agent is shown both')
    if until <= start:
        raise ValueError('the end must be in the future and after the start')
    if until - start > MOST_SECONDS:
        raise ValueError(f'a reservation lasts at most {MOST_SECONDS // 3600} hours')
    db.execute('DELETE FROM reservations WHERE until<=?', (now,))
    return db.execute('INSERT INTO reservations (host, start, until, who, why, at) VALUES (?,?,?,?,?,?)',
                      (host, start, until, who, why, now)).lastrowid


def standing(db, host, said, now):
    """``[(start, row)]`` still ahead or in force. *said* is the user's override: when he opened the computer after a
    reservation was made, it counts only from where his word ends."""
    found = []
    for row in db.execute('SELECT * FROM reservations WHERE host=? AND until>? ORDER BY start, id', (host, now)):
        start = row['start']
        if said and said['available'] and said['at'] >= row['at']:
            start = row['until'] if said['until'] is None else max(start, said['until'])
        if start < row['until']:
            found.append((start, row))
    return found


def in_force(found, now):
    return next((row for start, row in found if start <= now), None)


def without(free, found, now):
    """The ``free`` spans that end after *now*, with the reserved times cut out."""
    for start, row in found:
        free = [span._replace(start=begin, end=end) for span in free
                for begin, end in ((span.start, min(span.end, start)), (max(span.start, row['until']), span.end)) if begin < end and end > now]
    return free


def sentence(row, tz):
    until = datetime.fromtimestamp(row['until'], ZoneInfo(tz))
    return f'reserved by {row["who"]} until {until:%a %b} {until.day}, {until:%H:%M}: {row["why"]}'
