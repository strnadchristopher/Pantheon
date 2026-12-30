"""Where work runs. A caller says what the work needs and never names a computer.

``request`` answers at once from the last reports, ``status`` says what became of it, and ``sweep`` (every few seconds,
``gateway/compute_watch.py``) applies what changed: a person sat down, a computer died, a hold ended."""
from contextlib import contextmanager
import json
import re
import time
from typing import Literal, NamedTuple

from pydantic import BaseModel, Field

from hermes_cli.sqlite_util import write_txn
from hermes_constants import get_hermes_home

from . import machines, store

UNSTARTED_SECONDS = 120
LEAVE_SECONDS = 60      # an agent that can move gets this long to finish its step before it is paused
UNOWNED_SECONDS = 900   # nobody asked about it, and nothing of it runs
_LABEL = re.compile(r'(.+)/(\d+)')


class Request(BaseModel, extra='forbid'):
    id: str = Field(min_length=1)
    kind: Literal['job', 'agent', 'tools', 'lane']
    title: str
    owner: str | None = None
    needs: machines.Needs = machines.Needs()
    repeat_safe: bool = False
    exclusive_seconds: int | None = Field(default=None, gt=0)


class Placement(NamedTuple):
    """``state``: waiting, reserved, running, paused, lost or ended. ``run`` labels everything it starts on ``host``.

    ``leave``: finish the step at hand and call ``move``; this computer is wanted for something else. When the user
    wants it, a ``repeat_safe`` agent has LEAVE_SECONDS for that and all other work is paused at once."""
    id: str
    state: str
    host: str | None
    ssh: str | None
    run: str | None
    why: str
    refusals: dict
    leave: bool


def fleet():
    """The helpers' hub, or None where this Pantheon has none."""
    try:
        from gateway.fleet.client import FleetClient  # it arrives with the helper
    except ImportError:
        return None
    return FleetClient(get_hermes_home())


def _heard(ask, *args, **given):
    """The hub's answer, or None when it is down. A machine is never judged by a hub that did not answer."""
    if ask is None:
        return None
    try:
        return ask(*args, **given)
    except Exception as exc:  # health: allow BLE001 -- FleetError lives with the helper, which may not be installed
        if getattr(exc, 'reason', None) is None:
            raise
        return None


def sees_machines(client):
    """Whether any helper is connected. Without one, only this machine is known."""
    return any(host['connected'] for host in _heard(client and client.hosts) or [])


@contextmanager
def _writing(now, client):
    """One writer at a time, so two requests can never both take the last place."""
    hosts = _heard(client and client.hosts)
    with store.opened() as db:
        with write_txn(db):
            machines.refresh(db, now, hosts)
            yield db


def run_label(row):
    return f'{row["id"]}/{row["runs"]}'


def _row(db, placement_id):
    row = db.execute('SELECT * FROM placements WHERE id=?', (placement_id,)).fetchone()
    if row is None:
        raise ValueError(f'No placement {placement_id}')
    return row


def _set(db, row, **fields):
    db.execute(f'UPDATE placements SET {",".join(f"{key}=?" for key in fields)} WHERE id=?', (*fields.values(), row['id']))


def _wait(db, row, why):
    _set(db, row, state='waiting', host=None, placed_at=None, started=None, hold_end=None, paused=0, leaving_since=None, note=why)


def _answer(db, row, now):
    host = store.host(db, row['host']) if row['host'] and row['state'] in machines.PLACED else None
    if host is None:
        state = 'waiting' if row['state'] == 'draining' else row['state']
        return Placement(row['id'], state, None, None, None, row['note'], json.loads(row['refusals']), False)
    there = machines.state(db, host, now)
    held = machines.holder(db, host['name'])
    leave = there.name in ('closed', 'in_use') or bool(held and held['id'] != row['id'])
    return Placement(row['id'], 'paused' if row['paused'] else row['state'], host['name'], host['ssh'] or None, run_label(row),
                     there.why if leave else row['note'], {}, leave)


def _choose(db, row, now, without=None):
    """The computer for this work, or None with each one's reason."""
    needs, agent = machines.Needs.model_validate_json(row['needs']), row['kind'] in ('agent', 'tools')
    refusals, able = {}, []
    for host in db.execute('SELECT * FROM hosts').fetchall():
        why = 'it is leaving this one' if host['name'] == without else machines.refusal(
            db, host, needs, now, agent=agent, alone=row['exclusive_seconds'] is not None)
        if why:
            refusals[host['name']] = why
        else:
            able.append(host['name'])
    able.sort(key=lambda name: machines.rank(db, name, needs, agent=agent))
    return (able[0] if able else None), refusals


def _empty(db, host, row):
    return not machines.running_jobs(db, host) and all(other['id'] == row['id'] for other in machines.placed(db, host))


def _reserve(db, row, host, now):
    drained = row['exclusive_seconds'] is None or _empty(db, host, row)
    if not drained:
        return _set(db, row, state='draining', host=host, note=f'waiting for {host} to empty')
    return _set(db, row, state='reserved', host=host, runs=row['runs'] + 1, placed_at=now, paused=0, leaving_since=None,
                refusals='{}', note='')


def _fill(db, now):
    """Give every waiting request its computer, the oldest first."""
    for row in db.execute("SELECT * FROM placements WHERE state='draining' ORDER BY seq").fetchall():
        there = machines.state(db, store.host(db, row['host']), now)
        if there.name in ('down', 'paused', 'closed', 'in_use'):
            _wait(db, row, there.why)
        elif _empty(db, row['host'], row):
            _reserve(db, row, row['host'], now)
    for row in db.execute("SELECT * FROM placements WHERE state='waiting' ORDER BY since, seq").fetchall():
        host, refusals = _choose(db, row, now)
        if host:
            _reserve(db, row, host, now)
        else:
            _set(db, row, refusals=json.dumps(refusals), note=row['note'] or 'every computer is taken')


def request(ask, now=None, client=None):
    """Where this work goes. The same id asked again is the same placement; a lost or ended one is placed anew."""
    ask, now = Request.model_validate(ask), time.time() if now is None else now
    with _writing(now, client or fleet()) as db:
        given = {**ask.model_dump(exclude={'needs', 'id'}), 'needs': ask.needs.model_dump_json(), 'touched': now}
        row = db.execute('SELECT * FROM placements WHERE id=?', (ask.id,)).fetchone()
        if row is None:
            fields = {**given, 'id': ask.id, 'state': 'waiting', 'since': now}
            db.execute(f'INSERT INTO placements ({",".join(fields)}) VALUES ({",".join("?" * len(fields))})', tuple(fields.values()))
        elif row['state'] in ('lost', 'ended'):
            _set(db, row, **given, since=now, refusals='{}')
            _wait(db, row, '')
        else:
            _set(db, row, touched=now)
        _fill(db, now)
        return _answer(db, _row(db, ask.id), now)


def status(placement_id, now=None):
    """What became of it. Asking also says its caller is still there."""
    now = time.time() if now is None else now
    with store.opened() as db:
        row = _row(db, placement_id)
        _set(db, row, touched=now)
        return _answer(db, row, now)


def started(placement_id, now=None):
    """The work runs. False when its place is gone and it must ask again."""
    now = time.time() if now is None else now
    with store.opened() as db, write_txn(db):
        row = _row(db, placement_id)
        if row['state'] == 'reserved':
            hold = None if row['exclusive_seconds'] is None else now + row['exclusive_seconds']
            _set(db, row, state='running', started=now, touched=now, hold_end=hold)
        return row['state'] in machines.PLACED


def release(placement_id, outcome='finished', now=None, client=None):
    """It ended, or is not wanted any more. Safe to repeat."""
    now = time.time() if now is None else now
    with _writing(now, client or fleet()) as db:
        _set(db, _row(db, placement_id), state='ended', note=outcome, paused=0, hold_end=None, touched=now)
        _fill(db, now)


def move(placement_id, now=None, client=None):
    """Another computer for work that should leave this one. It keeps its place while there is none."""
    now = time.time() if now is None else now
    with _writing(now, client or fleet()) as db:
        row = _row(db, placement_id)
        host, refusals = _choose(db, row, now, without=row['host'])
        if row['state'] in machines.PLACED and host:
            _reserve(db, row, host, now)
        elif not host:
            _set(db, row, refusals=json.dumps(refusals))
        return _answer(db, _row(db, placement_id), now)


def pause_host(name, who, now=None):
    """The person's button: nothing new starts there, and what runs goes on."""
    with store.opened() as db:
        db.execute('INSERT OR REPLACE INTO pauses VALUES (?,?,?)',
                   (store.host(db, name)['name'], who, time.time() if now is None else now))


def resume_host(name):
    with store.opened() as db:
        db.execute('DELETE FROM pauses WHERE host=?', (store.host(db, name)['name'],))


def share(name):
    """End what has this computer to itself. The work itself goes on, and others may join it."""
    with store.opened() as db, write_txn(db):
        held = machines.holder(db, store.host(db, name)['name'])
        if held:
            db.execute('UPDATE placements SET exclusive_seconds=NULL, hold_end=NULL WHERE id=?', (held['id'],))
            db.execute('UPDATE jobs SET exclusive=0, draining=0 WHERE id=?', (held['id'],))


def _adopt(db, jobs, now):
    """A helper reports work this file does not know, as after a lost queue file: it counts, so nothing is stacked on it."""
    for job in jobs:
        label = _LABEL.fullmatch(job.get('label') or '')
        if label and not db.execute('SELECT 1 FROM placements WHERE id=?', (label[1],)).fetchone():
            db.execute("INSERT INTO placements (id, kind, title, needs, repeat_safe, state, host, runs, since, placed_at, started, "
                       "touched, note) VALUES (?,'tools',?,?,0,'running',?,?,?,?,?,?,'found running after a restart')",
                       (label[1], label[1], machines.Needs().model_dump_json(), job['host'], int(label[2]), now, now, now, now))


def _expire(db, jobs, now):
    for row in db.execute("SELECT * FROM placements WHERE state IN ('reserved','running')").fetchall():
        if row['state'] == 'reserved' and now - max(row['placed_at'], row['touched']) >= UNSTARTED_SECONDS:
            _set(db, row, state='ended', note='nobody started it')
        elif row['hold_end'] and now >= row['hold_end']:
            _set(db, row, state='ended', note='its time alone on the computer ended')
        elif jobs is not None and now - row['touched'] >= UNOWNED_SECONDS and run_label(row) not in {job.get('label') for job in jobs}:
            _set(db, row, state='ended', note='the agent it belonged to is gone')


def _bury(db, now):
    """Dead computers. Returns the runs that start again elsewhere, so the old ones are given up."""
    gone = []
    for row in db.execute("SELECT * FROM placements WHERE state IN ('reserved','running')").fetchall():
        if not machines.dead(db, row['host'], now):
            continue
        if row['repeat_safe']:
            gone.append(run_label(row))
            _wait(db, row, f'{row["host"]} stopped answering; it starts again elsewhere')
        else:
            _set(db, row, state='lost', paused=0, hold_end=None,
                 note=f'{row["host"]} stopped answering while it ran. It may have run in part, so it was not started again')
    return gone


def _yield_to_him(db, now):
    """Stop work where he sat down or closed the computer, and let it go on when he left. ``{run: 'pause' | 'resume'}``."""
    wanted = {}
    # A lane runs over its own ssh, not as a helper's job: nothing here can pause it, so it is never shown as paused.
    for row in db.execute("SELECT * FROM placements WHERE state='running' AND kind!='lane'").fetchall():
        there = machines.state(db, store.host(db, row['host']), now).name
        # A paused button hides whether he is there, and an unreachable host cannot say: both keep things as they are.
        # Work on the desktop moves the pointer itself, so there his presence cannot be told from the work.
        if there in ('down', 'paused') or json.loads(row['needs'])['desktop']:
            continue
        stop = there in ('closed', 'in_use')
        since = (row['leaving_since'] or now) if stop else None
        if since != row['leaving_since']:
            _set(db, row, leaving_since=since)
        if stop and row['kind'] == 'agent' and row['repeat_safe'] and not row['paused'] and now - since < LEAVE_SECONDS:
            continue  # its caller sees ``leave``, and pausing it now would freeze the step it has to finish
        if stop or row['paused']:
            wanted[run_label(row)] = 'pause' if stop else 'resume'
            _set(db, row, paused=int(stop))
    return wanted


def sweep(now=None, client=None):
    now, client = time.time() if now is None else now, client or fleet()
    jobs = _heard(client and client.jobs, open_only=True)
    with _writing(now, client) as db:
        _adopt(db, jobs or [], now)
        _expire(db, jobs, now)
        gone = _bury(db, now)
        wanted = _yield_to_him(db, now)
        _fill(db, now)
    # After the commit: a slow hub must not hold the file, and each of these is safe to repeat on the next pass.
    for job in jobs or []:
        label = job.get('label')
        if label in gone:
            _heard(client.abandon, job['id'])
        elif label in wanted and (job['state'] == 'paused') != (wanted[label] == 'pause'):
            _heard(getattr(client, wanted[label]), job['id'])
