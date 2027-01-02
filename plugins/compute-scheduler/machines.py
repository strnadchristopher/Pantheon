"""What each computer can take right now: the helpers' reports under the user's word, his pause button and the limits."""
import json
import shutil
import sys
import time
from typing import NamedTuple

import psutil
from pydantic import BaseModel

from . import opening, store

DEAD_SECONDS = 90   # no report for this long while the hub itself was up
GPU_BUSY = 40       # percent
GB = 1024 ** 3
PLACED = ('reserved', 'running')


class Gpu(BaseModel):
    busy_percent: int = 0
    held: bool | None = None


class Person(BaseModel):
    active: bool = False
    needed: bool = False  # a game or a call: work that yields stands still there
    locked: bool = False


class Metrics(BaseModel):
    at: float
    load1: float
    cpus: int
    ram_total: int
    ram_free: int
    disk_free: int
    gpu: Gpu | None = None
    person: Person | None = None
    xcode_build: bool | None = None


class Report(BaseModel):
    """One host as the hub describes it (``gateway/fleet``). Fields this scheduler does not use are ignored."""
    name: str
    connected: bool
    accepting: bool = True
    refusing: list[str] = []
    platform: str | None = None
    features: list[str] = []
    metrics: Metrics | None = None

    @property
    def system(self):
        return 'macos' if self.platform == 'darwin' else self.platform


class Needs(BaseModel, extra='forbid'):
    os: str | None = None
    gpu: bool = False
    desktop: bool = False
    xcode: bool = False
    cpu: int = 1
    ram_gb: float = 0
    disk_gb: float = 0
    features: list[str] = []


class State(NamedTuple):
    name: str
    why: str


def here():
    """This machine needs no helper to describe itself."""
    memory = psutil.virtual_memory()
    return Report(name=store.HERE, connected=True, platform=sys.platform,
                  metrics=Metrics(at=time.time(), load1=psutil.getloadavg()[0], cpus=psutil.cpu_count() or 1,
                                  ram_total=memory.total, ram_free=memory.available, disk_free=shutil.disk_usage(store.path().parent).free))


def refresh(db, now, hosts):
    """Keep what the helpers last said. ``hosts`` None: the hub did not answer, which says nothing about the machines."""
    known = {row['name'] for row in db.execute('SELECT name FROM hosts')}
    reports = [Report.model_validate(host) for host in hosts or []]
    for report in [here(), *(report for report in reports if report.name != store.HERE)]:
        if report.name not in known:
            continue
        before = db.execute('SELECT * FROM reports WHERE host=?', (report.name,)).fetchone()
        missing = None
        if not report.connected:
            # Counted only while someone was watching: after a gateway restart every helper needs a moment to call back.
            watched = before and now - before['checked'] < DEAD_SECONDS
            missing = before['missing_since'] if watched and before['missing_since'] else now
        db.execute('INSERT OR REPLACE INTO reports VALUES (?,?,?,?)', (report.name, report.model_dump_json(), now, missing))


def report(db, host):
    row = db.execute('SELECT data FROM reports WHERE host=?', (host,)).fetchone()
    return Report.model_validate_json(row['data']) if row else None


def dead(db, host, now):
    row = db.execute('SELECT missing_since FROM reports WHERE host=?', (host,)).fetchone()
    return bool(row and row['missing_since'] and now - row['missing_since'] >= DEAD_SECONDS)


def limits(db, host):
    return db.execute('SELECT * FROM limits WHERE host=?', (host,)).fetchone()


def pause(db, host):
    return db.execute('SELECT * FROM pauses WHERE host=?', (host,)).fetchone()


def placed(db, host):
    return db.execute(f'SELECT * FROM placements WHERE host=? AND state IN ({",".join("?" * len(PLACED))})',
                      (host, *PLACED)).fetchall()


def running_jobs(db, host):
    return [row for row in store.jobs(db, 'running') if row['host'] == host]


def holder(db, host):
    """The work that has, or waits to have, this computer to itself. The rest stays off it."""
    row = db.execute("SELECT * FROM placements WHERE host=? AND exclusive_seconds IS NOT NULL "
                     "AND state IN ('draining','reserved','running') ORDER BY seq", (host,)).fetchone()
    if row:
        return {'id': row['id'], 'title': row['title'], 'owner': row['owner'], 'start': row['started'], 'end': row['hold_end']}
    for job in store.jobs(db, *store.OPEN):
        if job['host'] == host and job['exclusive'] and (job['state'] == 'running' or job['draining']):
            return {'id': job['id'], 'title': job['title'], 'owner': job['owner'], 'start': job['started'], 'end': job['stop_at']}
    return None


def agents(db, host):
    """How many agents work there, and how many may."""
    said, most, rows = report(db, host), limits(db, host), placed(db, host)
    building = said and said.metrics and said.metrics.xcode_build or any(json.loads(row['needs']).get('xcode') for row in rows)
    return sum(row['kind'] in ('agent', 'tools') for row in rows), most['agents_xcode'] if building else most['agents']


def free(db, host, said):
    """Load per core and free RAM and disk in GB, with the work placed since the last report already taken off."""
    metrics = said.metrics
    rows = [row for row in placed(db, host) if row['state'] == 'reserved' or row['started'] > metrics.at]
    rows += [row for row in running_jobs(db, host) if row['needs'] and row['started'] > metrics.at]
    fresh = [json.loads(row['needs']) for row in rows]
    return ((metrics.load1 + sum(needs['cpu'] for needs in fresh)) / metrics.cpus,
            metrics.ram_free / GB - sum(needs['ram_gb'] for needs in fresh),
            metrics.disk_free / GB - sum(needs['disk_gb'] for needs in fresh))


def unreachable(db, host, now):
    said = report(db, host)
    if said is None or said.metrics is None:
        return 'no report from this computer yet'
    if not said.connected or now - said.metrics.at > DEAD_SECONDS:
        return 'the computer is off, asleep or unreachable'
    return None


def _short_of(db, host, needs=None):
    """What this computer has too little of, for *needs* or for any work at all."""
    said, most, needs = report(db, host), limits(db, host), needs or Needs(cpu=0)
    load, ram, disk = free(db, host, said)
    if disk < most['min_disk_gb'] + needs.disk_gb:
        return f'its disk is nearly full ({disk:.0f} GB free)'
    if ram < most['min_ram_gb'] + needs.ram_gb:
        return f'too little free memory ({max(ram, 0):.1f} GB)'
    if load >= most['load_per_core']:
        return f'it is busy (load {load:.1f} per core)'
    if not said.accepting:
        return f'its helper takes no new work ({", ".join(said.refusing) or "draining"})'
    return None


def person_active(said):
    return bool(said and said.metrics and said.metrics.person and said.metrics.person.active)


def needed(said):
    return person_active(said) and said.metrics.person.needed


def state(db, host_row, now):
    """The first reason that applies, as the fleet view shows it."""
    host = host_row['name']
    if why := unreachable(db, host, now):
        return State('down', why)
    if button := pause(db, host):
        return State('paused', f'Paused by {button["who"]}')
    if not opening.is_open(db, host_row, now):
        return State('closed', opening.availability(db, host_row, now))
    if person_active(report(db, host)):
        return State('in_use', 'A game or a call is using this computer' if needed(report(db, host)) else 'The user is on this computer')
    if held := holder(db, host):
        return State('held', f'"{held["title"]}" has it to itself')
    if why := _short_of(db, host):
        return State('full', why[0].upper() + why[1:])
    count, most = agents(db, host)
    if count >= most:
        return State('full', f'{count} of {most} agents')
    return State('open', opening.availability(db, host_row, now))


def _lacks(said, needs):
    if needs.os and needs.os != said.system:
        return f'not {needs.os}'
    missing = {*needs.features, *(['xcode'] if needs.xcode else [])} - set(said.features)
    return f'it has no {", ".join(sorted(missing))}' if missing else None


def _taken(db, host, said, needs):
    """The GPU and the screen are never shared. A computer that cannot tell about one does not offer it."""
    gpu, person = said.metrics.gpu, said.metrics.person
    if needs.gpu and gpu is None:
        return 'it has no GPU for this'
    if needs.desktop and person is None:
        return 'it has no screen for this'
    if needs.desktop and person.locked:
        return 'the screen is locked'
    used = {name for row in placed(db, host) for name in ('gpu', 'desktop') if json.loads(row['needs']).get(name)}
    used |= {name for row in running_jobs(db, host) for name in json.loads(row['resources'])}
    for name, wanted in (('gpu', needs.gpu), ('desktop', needs.desktop)):
        if wanted and name in used:
            return f'other work has the {"GPU" if name == "gpu" else "screen"}'
    if needs.gpu and (gpu.busy_percent >= GPU_BUSY or gpu.held is not False):
        return 'something else has the GPU'
    return None


def refusal(db, host_row, needs, now, *, agent, alone, beside=False):
    """Why this work cannot go to this computer now, or None. *alone*: it waits for the rest to finish there first.
    *beside*: it may run next to the person while they only type and read, at the lowest priority."""
    host, now_is = host_row['name'], state(db, host_row, now)
    said = report(db, host)
    if now_is.name == 'in_use' and beside and not (alone or needs.gpu or needs.desktop or needed(said)):
        if held := holder(db, host):
            return f'"{held["title"]}" has it to itself'
    elif now_is.name not in ('open', 'full'):
        return now_is.why
    if why := _lacks(said, needs):
        return why
    if alone:
        return 'too little free disk' if free(db, host, said)[2] < limits(db, host)['min_disk_gb'] + needs.disk_gb else None
    count, most = agents(db, host)
    if agent and count >= most:
        return f'{count} of {most} agents'
    return _taken(db, host, said, needs) or _short_of(db, host, needs)


def choose(db, needs, now, *, agent, alone, beside, without=None):
    """The computer for this work, or None with each one's reason. One the person is at comes after all the others."""
    refusals = {}
    for next_to_them in (False, True) if beside else (False,):
        able = []
        for host in db.execute('SELECT * FROM hosts').fetchall():
            why = 'it is leaving this one' if host['name'] == without else refusal(
                db, host, needs, now, agent=agent, alone=alone, beside=next_to_them)
            if why:
                refusals[host['name']] = why
            else:
                able.append(host['name'])
        if able:
            return min(able, key=lambda name: rank(db, name, needs, agent=agent)), refusals
    return None, refusals


def never(db, needs):
    """Why no computer could take this work, whatever they are doing now, or None when one could."""
    lacking = {}
    for host in db.execute('SELECT name FROM hosts').fetchall():
        said = report(db, host['name'])
        why = said and _lacks(said, needs)
        if said and not why and needs.gpu and 'gpu' not in said.features and not (said.metrics and said.metrics.gpu):
            why = 'it has no GPU for this'
        if not why:
            return None
        lacking[host['name']] = why
    return '; '.join(f'{name}: {why}' for name, why in lacking.items())


def rank(db, host, needs, *, agent):
    """Lowest first: this machine last, then the one with the most room."""
    count, most = agents(db, host)
    said = report(db, host)
    load = free(db, host, said)[0] + needs.cpu / said.metrics.cpus
    return (host == store.HERE, (count + 1) / most if agent and most else load, load)
