"""The queue, the free hours and the watcher's notices: one SQLite file per profile."""
from contextlib import contextmanager
import json
import time
from uuid import uuid4

from hermes_cli.sqlite_util import add_column_if_missing, open_db, write_txn
from hermes_constants import get_hermes_home

from . import reservations, windows

OPEN = ('queued', 'running')
RESOURCES = ('gpu', 'cpu', 'desktop')
FALLBACKS = ('wait', 'other_host', 'split', 'tell')
# The user's computer has free hours. The others have none set, so they are always open to a job sent there.
HOSTS = (('archie', 'archie', 'America/Chicago', 'Sun-Fri 02:00-16:00'),
         ('sonnet', 'm1', 'America/Chicago', 'always'),
         ('haiku', 'haiku', 'America/Chicago', 'always'),
         ('noah', '', 'America/Chicago', 'always'))
HERE = 'noah'  # this machine: no ssh name, and the last choice, because the gateway answers the user from it
# What each computer takes at once. Starting values, tuned by measurement in the queue file, never here.
# host, agents, agents during an Xcode build, load per core, free RAM (GB), free disk (GB)
LIMITS = (('archie', 10, 10, 1.5, 4, 20), ('sonnet', 6, 2, 1.5, 2, 20), ('haiku', 3, 3, 1.5, 1.5, 5),
          ('noah', 2, 2, 1.0, 1.5, 10))
VERSION = 5  # raise it with every change to the schema or the rows above
_SCHEMA = """
CREATE TABLE IF NOT EXISTS hosts (name TEXT PRIMARY KEY, ssh TEXT NOT NULL, tz TEXT NOT NULL, hours TEXT NOT NULL,
  seen TEXT NOT NULL DEFAULT '{}');
CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, title TEXT NOT NULL, host TEXT NOT NULL, command TEXT NOT NULL,
  steps TEXT, from_here INTEGER NOT NULL DEFAULT 0, resources TEXT NOT NULL, exclusive INTEGER NOT NULL DEFAULT 0,
  seconds INTEGER NOT NULL, checkpoint INTEGER NOT NULL DEFAULT 0, deadline REAL, fallback TEXT NOT NULL,
  other_host TEXT, after TEXT, owner TEXT, asked TEXT, state TEXT NOT NULL DEFAULT 'queued', note TEXT NOT NULL DEFAULT '',
  created REAL NOT NULL, not_before REAL NOT NULL DEFAULT 0, blocked_since REAL, runs INTEGER NOT NULL DEFAULT 0,
  failures INTEGER NOT NULL DEFAULT 0, tries INTEGER NOT NULL DEFAULT 2, started REAL, ended REAL, stop_at REAL,
  unseen_since REAL, quiet_told INTEGER NOT NULL DEFAULT 0, missed_told INTEGER NOT NULL DEFAULT 0,
  cancel INTEGER NOT NULL DEFAULT 0, tail TEXT NOT NULL DEFAULT '', draining INTEGER NOT NULL DEFAULT 0,
  anywhere INTEGER NOT NULL DEFAULT 0, needs TEXT, refusals TEXT NOT NULL DEFAULT '{}', paused INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS events (seq INTEGER PRIMARY KEY, job TEXT NOT NULL, at REAL NOT NULL, what TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS orphans (run TEXT PRIMARY KEY, host TEXT NOT NULL, here INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS notices (id TEXT PRIMARY KEY, job TEXT NOT NULL, text TEXT NOT NULL, problem INTEGER NOT NULL,
  level INTEGER NOT NULL DEFAULT 0, due REAL NOT NULL, settled INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS overrides (host TEXT PRIMARY KEY, available INTEGER NOT NULL, until REAL, who TEXT NOT NULL,
  words TEXT NOT NULL, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS limits (host TEXT PRIMARY KEY, agents INTEGER NOT NULL, agents_xcode INTEGER NOT NULL,
  load_per_core REAL NOT NULL, min_ram_gb REAL NOT NULL, min_disk_gb REAL NOT NULL);
CREATE TABLE IF NOT EXISTS pauses (host TEXT PRIMARY KEY, who TEXT NOT NULL, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS reports (host TEXT PRIMARY KEY, data TEXT NOT NULL, checked REAL NOT NULL, missing_since REAL);
CREATE TABLE IF NOT EXISTS placements (seq INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, kind TEXT NOT NULL,
  title TEXT NOT NULL, owner TEXT, needs TEXT NOT NULL, repeat_safe INTEGER NOT NULL, exclusive_seconds INTEGER,
  state TEXT NOT NULL, host TEXT, runs INTEGER NOT NULL DEFAULT 0, paused INTEGER NOT NULL DEFAULT 0,
  note TEXT NOT NULL DEFAULT '', refusals TEXT NOT NULL DEFAULT '{}', since REAL NOT NULL, placed_at REAL, started REAL,
  touched REAL NOT NULL, hold_end REAL, leaving_since REAL);
"""


def path():
    return get_hermes_home() / 'plugin-data' / 'compute-scheduler' / 'queue.db'


def _initialize(db):
    """Only the first open of a version writes. Many agents ask at once, and an open must not queue behind their writes."""
    if db.execute('PRAGMA user_version').fetchone()[0] >= VERSION:
        return
    with write_txn(db):
        for statement in filter(str.strip, _SCHEMA.split(';')):
            db.execute(statement)
        db.execute(reservations.SCHEMA)
        add_column_if_missing(db, 'jobs', 'draining', 'draining INTEGER NOT NULL DEFAULT 0')
        add_column_if_missing(db, 'jobs', 'anywhere', 'anywhere INTEGER NOT NULL DEFAULT 0')
        add_column_if_missing(db, 'jobs', 'needs', 'needs TEXT')
        add_column_if_missing(db, 'jobs', 'refusals', "refusals TEXT NOT NULL DEFAULT '{}'")
        add_column_if_missing(db, 'jobs', 'paused', 'paused INTEGER NOT NULL DEFAULT 0')
        add_column_if_missing(db, 'placements', 'leaving_since', 'leaving_since REAL')
        db.executemany('INSERT OR IGNORE INTO hosts (name, ssh, tz, hours) VALUES (?,?,?,?)', HOSTS)
        db.execute("UPDATE hosts SET ssh='haiku' WHERE name='haiku' AND ssh='ideapad'")  # version 1's name for it
        db.executemany('INSERT OR IGNORE INTO limits VALUES (?,?,?,?,?,?)', LIMITS)
        db.execute(f'PRAGMA user_version={VERSION}')


@contextmanager
def opened():
    db = open_db(path(), db_label='compute queue', busy_timeout_ms=30_000, wal_lock_retries=8, initialize=_initialize)
    try:
        with db:
            yield db
    finally:
        db.close()


def awaited(db):
    """The chats a job will still message: it is open, or its result has not been delivered to them. A result that went
    to someone above them instead holds them no longer."""
    return frozenset(row['owner'] for row in db.execute(
        f'SELECT owner FROM jobs WHERE state IN ({",".join("?" * len(OPEN))}) UNION '
        'SELECT jobs.owner FROM notices JOIN jobs ON jobs.id=notices.job WHERE notices.settled=0 AND notices.level=0',
        OPEN) if row['owner'])


def host(db, name):
    row = db.execute('SELECT * FROM hosts WHERE name=? OR ssh=?', (name, name)).fetchone()
    if row is None:
        known = ', '.join(r['name'] for r in db.execute('SELECT name FROM hosts ORDER BY name'))
        raise ValueError(f'No host named "{name}". Hosts: {known}')
    return row


def override(db, host_name, now):
    """What the user last said about this computer, while it still holds. It outranks the weekly hours."""
    return db.execute('SELECT * FROM overrides WHERE host=? AND (until IS NULL OR until>?)', (host_name, now)).fetchone()


def set_override(db, host_name, now, *, available, until, who, words):
    """``until`` None is "until further notice". Closing a computer also ends the leave earlier jobs had to run at once."""
    if until is not None and until <= now:
        raise ValueError('until must be in the future')
    db.execute('INSERT OR REPLACE INTO overrides (host, available, until, who, words, at) VALUES (?,?,?,?,?,?)',
               (host_name, int(available), until, who, words, now))
    if not available:
        for row in jobs(db, *OPEN):
            if row['host'] == host_name and row['asked']:
                change(db, row['id'], asked=None)
                record(db, row['id'], now, f'the user closed {host_name} after asking for it: "{words}"')


def end_override(db, host_name):
    if not db.execute('DELETE FROM overrides WHERE host=?', (host_name,)).rowcount:
        raise ValueError(f'{host_name} follows its weekly hours already')


def reservation(db, host_name, now):
    """The reservation that keeps agents off this computer now, if one does."""
    return reservations.in_force(reservations.standing(db, host_name, override(db, host_name, now), now), now)


def free(db, host_row, now):
    """The spans this computer is open to agents: its weekly hours under the user's override, less what is reserved."""
    spans = windows.spans(host_row['hours'], host_row['tz'], now)
    said = override(db, host_row['name'], now)
    if said:
        spans = windows.overridden(spans, now, available=said['available'], until=said['until'])
    return reservations.without(spans, reservations.standing(db, host_row['name'], said, now), now)


def job(db, job_id):
    row = db.execute('SELECT * FROM jobs WHERE id=?', (job_id,)).fetchone()
    if row is None:
        raise ValueError(f'No job {job_id}')
    return row


def jobs(db, *states):
    return db.execute(f'SELECT * FROM jobs WHERE state IN ({",".join("?" * len(states))}) '
                      'ORDER BY asked IS NULL, created, rowid', states).fetchall()


def add(db, now=None, **fields):
    fields = {'id': uuid4().hex[:8], 'created': time.time() if now is None else now, **fields}
    db.execute(f'INSERT INTO jobs ({",".join(fields)}) VALUES ({",".join("?" * len(fields))})', tuple(fields.values()))
    record(db, fields['id'], fields['created'], 'queued' + (f'; the user asked for it now: "{fields["asked"]}"'
                                                            if fields.get('asked') else ''))
    return fields['id']


def change(db, job_id, expected=None, **fields):
    """Write *fields*; with *expected*, only while the job is still in that state. True when it was written."""
    sql, values = f'UPDATE jobs SET {",".join(f"{key}=?" for key in fields)} WHERE id=?', [*fields.values(), job_id]
    if expected is not None:
        sql, values = sql + ' AND state=?', [*values, expected]
    return db.execute(sql, values).rowcount == 1


def record(db, job_id, at, what):
    db.execute('INSERT INTO events (job, at, what) VALUES (?,?,?)', (job_id, at, what))


def notify(db, row, now, text, *, problem=True):
    db.execute('INSERT INTO notices (id, job, text, problem, due) VALUES (?,?,?,?,?)',
               (uuid4().hex, row['id'], text, int(problem), now))


def settle(db, job_id):
    """Someone who can act has looked at the job: its open problems climb no further."""
    db.execute('UPDATE notices SET settled=1 WHERE job=? AND level>0', (job_id,))


def heard(db, job_id):
    """The chat that queued the job has its result in hand: nothing is left to tell it."""
    db.execute('UPDATE notices SET settled=1 WHERE job=?', (job_id,))


def cancel(db, job_id, now, who):
    row = job(db, job_id)
    if row['state'] not in OPEN:
        raise ValueError(f'Job {job_id} is already {row["state"]}')
    if not change(db, job_id, 'queued', state='cancelled', ended=now, note=f'cancelled by {who}'):
        change(db, job_id, cancel=1, note=f'stopping: cancelled by {who}')
    record(db, job_id, now, f'cancelled by {who}')


def ask_now(db, job_id, now, words):
    """The user's own request, recorded with his words: the free hours no longer hold this job."""
    if not change(db, job_id, 'queued', asked=words, not_before=0):
        raise ValueError(f'Job {job_id} is not waiting')
    record(db, job_id, now, f'the user asked for it now: "{words}"')


def seen(host_row):
    return json.loads(host_row['seen'])
