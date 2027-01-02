"""One pass over the queue: check what runs, start what may start, move what does not fit, and say what went wrong.

``tick`` takes the clock and the link to the hosts, so every rule here is tested without either. Nothing in it speaks to
the user: a notice goes to the job's owner and climbs only while nobody deals with it (``gateway/compute_watch.py``)."""
from concurrent.futures import ThreadPoolExecutor
import json

from hermes_constants import get_hermes_home

from . import link, machines, placement, store, windows
from .opening import clock, is_open, why_closed

IN_USE_SECONDS = 600    # the pointer moved this recently
LOST_SECONDS = 300      # a running job's host has not answered for this long
BLOCKED_SECONDS = 1800  # a job that may use another host stops waiting for this one
QUIET_SECONDS = 1800    # no output for this long
RETRY_SECONDS = 120


def run_id(row):
    return f'{row["id"]}-{row["runs"]}'


def _ssh(host, row):
    return None if row['from_here'] else host['ssh'] or None


def _limit(row):
    return max(2 * row['seconds'], row['seconds'] + 600)


def _look(db, now, call):
    """Probe every host with open work, at the same time. ``{host name: what was seen}``."""
    open_jobs = store.jobs(db, *store.OPEN)
    names, anywhere = {row['host'] for row in open_jobs}, any(row['anywhere'] and row['state'] == 'queued' for row in open_jobs)
    hosts = [host for host in db.execute('SELECT * FROM hosts').fetchall() if host['name'] in names or (
        anywhere and host['name'] != store.HERE and not machines.unreachable(db, host['name'], now))]
    if not hosts:
        return {}
    with ThreadPoolExecutor(len(hosts)) as pool:
        answers = list(pool.map(lambda host: call(host['ssh'] or None, {'do': 'probe'}), hosts))
    found = {}
    for host, answer in zip(hosts, answers):
        before = store.seen(host)
        after = {**(answer or {}), 'up': answer is not None, 'at': now, 'moved': before.get('moved', 0)}
        if answer is None:
            after['cursor'] = before.get('cursor')
        elif answer.get('idle') is not None:
            after['moved'] = now - answer['idle']
        elif 'cursor' in before and answer.get('cursor') != before['cursor']:
            after['moved'] = now
        db.execute('UPDATE hosts SET seen=? WHERE name=?', (json.dumps(after), host['name']))
        found[host['name']] = after
    db.commit()
    return found


def in_use(seen, now):
    return not seen.get('locked') and (bool(seen.get('fullscreen')) or now - seen.get('moved', 0) < IN_USE_SECONDS)


def _unreachable(seen):
    return None if seen.get('up') else 'the computer is off, asleep or unreachable'


def _full(db, host, seen):
    """Even a job the user asked for does not start on a nearly full disk: it would fail, and could fill the rest."""
    gb = seen.get('disk_free', float('inf')) / machines.GB
    return f'the disk of {host} is nearly full ({gb:.0f} GB free)' if gb < machines.limits(db, host)['min_disk_gb'] else None


def _taken(db, row):
    """The other work on this computer that this job cannot run beside, whether it was queued or placed."""
    needs, host = set(json.loads(row['resources'])), row['host']
    if button := machines.pause(db, host):
        return f'{button["who"]} paused {host}'
    held = machines.holder(db, host)
    if held and held['id'] != row['id']:
        return f'"{held["title"]}" has {host} to itself'
    for other in machines.running_jobs(db, host):
        if row['exclusive'] or needs & set(json.loads(other['resources'])) & {'gpu', 'desktop'}:
            return f'job {other["id"]} is using it'
    for other in machines.placed(db, host):
        if row['exclusive'] or any(json.loads(other['needs']).get(name) for name in needs & {'gpu', 'desktop'}):
            return f'"{other["title"]}" is using it'
    return None


def _blocked(row, seen, now):
    """Why the user's own use keeps this job off its host right now, or None. He wins over a job that needs his GPU, his
    screen or the whole machine; a plain build runs at low priority beside him."""
    needs = set(json.loads(row['resources']))
    if 'desktop' in needs and seen.get('locked'):
        return 'the screen is locked'
    if row['asked']:
        return None
    if (needs & {'gpu', 'desktop'} or row['exclusive']) and in_use(seen, now):
        return 'the user is on the computer'
    if 'gpu' in needs and (seen.get('gpu_busy') or seen.get('gpu_held')):
        return 'something else has the GPU'
    return None


def _requeue(db, row, now, why, **fields):
    store.change(db, row['id'], state='queued', note=why, started=None, stop_at=None, unseen_since=None, quiet_told=0,
                 paused=0, blocked_since=None, **fields)
    store.record(db, row['id'], now, why)


def _failed(db, row, now, why):
    """The computer let the job down: try again, on another one when there is one, until the tries run out."""
    failures = row['failures'] + 1
    if failures < row['tries']:
        moved = {'host': row['other_host'], 'other_host': None} if row['other_host'] else {}
        where = f' on {row["other_host"]}' if moved else ''
        return _requeue(db, row, now, f'{why}; trying again{where}', failures=failures, not_before=now + RETRY_SECONDS, **moved)
    _over(db, row, now, why, failures)


def _over(db, row, now, why, failures=1):
    """The job itself failed. The same command would fail the same way, so its owner hears at once."""
    store.change(db, row['id'], state='failed', note=why, failures=failures, ended=now, paused=0)
    store.record(db, row['id'], now, f'failed: {why}')
    store.notify(db, row, now, f'It failed: {why}.')


def _unplaced(db, row, now, why):
    store.change(db, row['id'], state='unplaced', note=why, ended=now)
    store.record(db, row['id'], now, why)
    store.notify(db, row, now, f'It was not run: {why}. Submit it again with a different length, host or deadline.')


def _check(db, row, seen, now, call):
    host = store.host(db, row['host'])
    ssh, run = _ssh(host, row), run_id(row)
    answer = call(ssh, {'do': 'status', 'run': run})
    if answer is None:
        since = row['unseen_since'] or now
        store.change(db, row['id'], unseen_since=since)
        if now - since >= LOST_SECONDS:
            # It may still be running over there, and must not run twice: stopped when the host answers again.
            db.execute('INSERT OR IGNORE INTO orphans VALUES (?,?,?)', (run, row['host'], row['from_here']))
            _failed(db, row, now, f'{row["host"]} stopped answering while it ran')
        return
    paused = int(bool(answer.get('paused')))
    if paused != row['paused']:
        store.record(db, row['id'], now, 'it gave way to the user' if paused else 'it went on')
    store.change(db, row['id'], unseen_since=None, tail=answer.get('tail', ''), paused=paused,
                 note='paused while the user needs the computer' if paused else 'running')
    db.commit()  # stopping it can take half a minute, and the tool and the pane write too
    # Read again: a cancel may have arrived while the host was answering.
    row = store.job(db, row['id'])
    if answer['state'] == 'ended':
        return _ended(db, row, answer, now)
    if answer['state'] != 'running':
        return _failed(db, row, now, answer.get('why') or 'it disappeared before it finished')
    needs, why, resume = set(json.loads(row['resources'])), None, True
    if row['cancel']:
        why = 'cancelled'
    elif not row['asked'] and not is_open(db, host, now):
        why = why_closed(db, host, now)
    elif 'desktop' in needs and seen.get('locked'):
        why = 'the screen was locked'
    # A desktop job moves the pointer itself, so there only a fullscreen program of his counts for the others.
    elif not row['asked'] and 'desktop' not in needs and ('gpu' in needs or row['exclusive']) and in_use(seen, now):
        why = 'the user started using the computer'
    elif not answer.get('keeps_time') and now - row['started'] > _limit(row):  # a helper leaves out the time it stood still
        why, resume = f'it ran past twice its expected {row["seconds"] // 60} minutes', False
    if why is None:
        if answer.get('quiet', 0) >= QUIET_SECONDS and not row['quiet_told']:
            store.change(db, row['id'], quiet_told=1)
            store.record(db, row['id'], now, 'no output for 30 minutes')
            store.notify(db, row, now, 'It is still running but has printed nothing for 30 minutes. Check it, or cancel it.')
        return
    stopped = call(ssh, {'do': 'stop', 'run': run})
    if stopped is None or stopped['state'] == 'running':
        return  # the next pass tries again
    if stopped['state'] == 'ended' and stopped['reason'] == 'exit':
        return _ended(db, row, stopped, now)  # it finished first
    if row['cancel']:
        store.change(db, row['id'], state='cancelled', ended=now)
        store.record(db, row['id'], now, 'stopped')
    elif resume:
        _requeue(db, row, now, f'stopped because {why}; it waits for its next turn')
    else:
        _over(db, row, now, why)


def _ended(db, row, answer, now):
    if row['cancel'] and answer['reason'] != 'exit':
        store.change(db, row['id'], state='cancelled', ended=now)
        return store.record(db, row['id'], now, 'stopped')
    if answer['reason'] == 'window':
        if row['checkpoint'] and not row['asked']:
            return _requeue(db, row, now, 'stopped at the end of the free hours; it goes on in the next ones')
        if is_open(db, store.host(db, row['host']), now):
            return _over(db, row, now, f'it ran past twice its expected {row["seconds"] // 60} minutes')
        return _failed(db, row, now, 'it was still running when its time ended')
    if answer['reason'] == 'limit':
        return _over(db, row, now, answer['why'])
    if answer['code'] != 0:
        return _over(db, row, now, f'it exited with code {answer["code"]}')
    store.change(db, row['id'], state='done', note='finished', ended=now, paused=0)
    store.record(db, row['id'], now, 'finished')
    if not db.execute('SELECT 1 FROM jobs WHERE after=?', (row['id'],)).fetchone():
        store.notify(db, row, now, 'It finished.', problem=False)


def _split(db, row, now):
    previous = None
    for index, step in enumerate(json.loads(row['steps']), 1):
        copied = {key: row[key] for key in ('host', 'from_here', 'resources', 'exclusive', 'checkpoint', 'deadline', 'owner', 'anywhere', 'needs')}
        previous = store.add(db, now, **copied, title=f'{row["title"]} ({index})', command=step['command'],
                             seconds=step['minutes'] * 60, fallback='wait', after=previous)
    store.change(db, row['id'], state='split', note='split into its steps', ended=now)
    store.record(db, row['id'], now, 'did not fit; split into its steps')


def _misfit(db, row, host, plan, now):
    """It does not fit the hours at hand. True when the job left this host's queue."""
    fallback = row['fallback']
    if fallback == 'other_host' and row['other_host']:
        _requeue(db, row, now, f'did not fit on {row["host"]}; moved to {row["other_host"]}',
                 host=row['other_host'], other_host=None, fallback='wait')
    elif fallback == 'split' and row['steps']:
        _split(db, row, now)
    elif fallback == 'tell' or plan.at is None:
        _unplaced(db, row, now, f'it does not fit the hours {row["host"]} is free ({host["hours"]})'
                                + (' before its deadline' if row['deadline'] else ''))
    else:
        return False
    return True


def _closed(db, row, now):
    """The user closed this computer until further notice. The job waits for him to open it, unless it has somewhere else
    to go, asked to be told, or can no longer meet its deadline. ``_missed`` tells its owner that it waits."""
    why = f'the user closed {row["host"]} until further notice'
    if row['other_host']:
        return _requeue(db, row, now, f'{why}; moved to {row["other_host"]}', host=row['other_host'], other_host=None,
                        fallback='wait' if row['fallback'] == 'other_host' else row['fallback'])
    if row['fallback'] == 'tell' or (row['deadline'] and now + row['seconds'] > row['deadline']):
        return _unplaced(db, row, now, why)
    return store.change(db, row['id'], note=f'waiting: {why}', blocked_since=row['blocked_since'] or now)


def _pick(db, row, now):
    """The computer for a job that named none, or None with each one's reason on the job."""
    needs = machines.Needs.model_validate_json(row['needs'])
    host, refusals = machines.choose(db, needs, now, agent=False, alone=bool(row['exclusive']), beside=True, without=store.HERE)
    refusals.pop(store.HERE, None)  # never offered: it answers the user
    if host is None:
        store.change(db, row['id'], note='waiting: every computer is taken', refusals=json.dumps(refusals),
                     blocked_since=row['blocked_since'] or now)
    else:
        store.change(db, row['id'], host=host, refusals='{}')
    return host


def _place(db, row, all_seen, now, call):
    if row['after']:
        before = store.job(db, row['after'])
        if before['state'] in store.OPEN:
            return store.change(db, row['id'], note=f'after job {before["id"]}')
        if before['state'] != 'done':
            return _unplaced(db, row, now, f'job {before["id"]}, which comes before it, was {before["state"]}')
    if row['anywhere'] and row['not_before'] <= now:
        if _pick(db, row, now) is None:
            return None
        row = store.job(db, row['id'])
    if row['host'] not in all_seen:  # moved here during this pass
        return None
    host, seen = store.host(db, row['host']), all_seen[row['host']]
    if row['asked']:
        until = now + _limit(row)
    else:
        said = store.override(db, host['name'], now)
        if said and not said['available'] and said['until'] is None:
            return _closed(db, row, now)
        plan = windows.plan(store.free(db, host, now), now, seconds=row['seconds'],
                            checkpoint=row['checkpoint'], deadline=row['deadline'])
        if not plan.fits and _misfit(db, row, host, plan, now):
            return None
        if plan.at > now:
            return store.change(db, row['id'], note=f'starts {clock(plan.at, host["tz"])}', blocked_since=None)
        until = min(plan.until, now + _limit(row)) if not row['checkpoint'] else plan.until
    if row['not_before'] > now:
        return None
    shared = _taken(db, row)
    # Work already there finishes first and nothing new joins it, so a job that wants the computer alone gets its turn.
    store.change(db, row['id'], draining=int(bool(row['exclusive'] and shared)))
    if why := _unreachable(seen) or _full(db, host['name'], seen) or shared or _blocked(row, seen, now):
        since = row['blocked_since'] or now
        if row['other_host'] and now - since >= BLOCKED_SECONDS:
            return _requeue(db, row, now, f'{why}; moved to {row["other_host"]}', host=row['other_host'], other_host=None)
        return store.change(db, row['id'], note=f'waiting: {why}', blocked_since=since)
    if not store.change(db, row['id'], 'queued', state='running', note='running', runs=row['runs'] + 1, started=now,
                        stop_at=until, blocked_since=None, tail=''):
        return None  # cancelled meanwhile
    store.record(db, row['id'], now, f'started on {row["host"]}')
    db.commit()  # before the host hears of it: a crash here is found by the next pass, never started twice
    row = store.job(db, row['id'])
    call(_ssh(host, row), {'do': 'start', 'run': run_id(row),
                           'spec': {'job': row['id'], 'command': row['command'], 'stop_at': until,
                                    'yields': not row['asked'] and 'desktop' not in json.loads(row['resources'])}})
    return None


def _missed(db, row, host, now):
    """The hours a waiting job was held for closed without it: its owner hears that once."""
    if row['blocked_since'] and not row['missed_told'] and not row['asked'] and not is_open(db, host, now):
        store.change(db, row['id'], missed_told=1)
        why = why_closed(db, host, now)
        store.record(db, row['id'], now, f'{why} before it could start')
        store.notify(db, row, now, f'{why[0].upper()}{why[1:]} before it could start ({row["note"]}). It stays queued.')


def tick(db, now, call=None):
    if call is None:
        names = {host['ssh']: host['name'] for host in db.execute('SELECT * FROM hosts') if host['ssh']}
        call = link.Helpers(placement.fleet(), names, expected=(get_hermes_home() / 'fleet' / 'hosts.json').is_file())
    for orphan in db.execute('SELECT * FROM orphans').fetchall():
        host = store.host(db, orphan['host'])
        answer = call(None if orphan['here'] else host['ssh'] or None, {'do': 'stop', 'run': orphan['run']})
        if answer is not None and answer['state'] != 'running':
            db.execute('DELETE FROM orphans WHERE run=?', (orphan['run'],))
            db.commit()
    seen = _look(db, now, call)
    for row in store.jobs(db, 'running'):
        _check(db, row, seen.get(row['host'], {}), now, call)
        db.commit()
    for row in store.jobs(db, 'queued'):
        _missed(db, row, store.host(db, row['host']), now)
        _place(db, row, seen, now, call)
        db.commit()
