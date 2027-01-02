"""The fleet as a person sees it: each computer, why it does or does not take work, and what runs there."""
import json
import time

from . import machines, opening, placement, store


def _work(row, kind=None):
    paused = row['paused']
    return {'id': row['id'], 'kind': kind or row['kind'], 'title': row['title'], 'owner': row['owner'],
            'state': 'paused' if paused else row['state'], 'started': row['started']}


def _load(said):
    metrics = said and said.metrics
    if not metrics:
        return None
    return {'cpu': metrics.load1 / metrics.cpus, 'ram': 1 - metrics.ram_free / metrics.ram_total,
            'disk_free_gb': metrics.disk_free / machines.GB, 'gpu_busy': metrics.gpu and metrics.gpu.busy_percent >= machines.GPU_BUSY}


def _computer(db, host, now):
    name = host['name']
    state, said, button = machines.state(db, host, now), machines.report(db, name), machines.pause(db, name)
    word, spans, (count, most) = store.override(db, name, now), store.free(db, host, now), machines.agents(db, name)
    is_open = opening.is_open(db, host, now)
    return {'name': name, 'label': name.capitalize(), 'state': state.name, 'why': state.why,
            'reported_at': said.metrics.at if said and said.metrics else None, 'load': _load(said),
            'agents': {'running': count, 'limit': most}, 'hours': host['hours'],
            'open_until': spans[0].end if is_open and not opening.always(spans, now) else None,
            'opens_at': spans[0].start if spans and not is_open else None,
            'override': {'available': bool(word['available']), **{key: word[key] for key in ('until', 'who', 'words', 'at')}} if word else None,
            'paused': {'who': button['who'], 'at': button['at']} if button else None, 'hold': machines.holder(db, name),
            'work': [*(_work(row) for row in machines.placed(db, name)), *(_work(row, 'job') for row in machines.running_jobs(db, name))]}


def _waiting(row, kind=None):
    return {'id': row['id'], 'kind': kind or row['kind'], 'title': row['title'], 'owner': row['owner'], 'why': row['note'],
            'since': row['created'] if kind else row['since'], 'hosts': {row['host']: row['note']} if kind and not row['anywhere'] else json.loads(row['refusals'])}


def snapshot(now=None):
    now = time.time() if now is None else now
    with store.opened() as db:
        waiting = db.execute("SELECT * FROM placements WHERE state IN ('waiting','draining') ORDER BY since, seq").fetchall()
        return {'at': now, 'hosts': [_computer(db, host, now) for host in db.execute('SELECT * FROM hosts ORDER BY rowid').fetchall()],
                'waiting': [*map(_waiting, waiting), *(_waiting(row, 'job') for row in store.jobs(db, 'queued'))]}


def control(host, do, who):
    """The person's buttons. Pressing one again changes nothing."""
    with store.opened() as db:
        store.host(db, host)
        if do == 'end_override':
            db.execute('DELETE FROM overrides WHERE host=?', (host,))
    if do == 'release_hold':
        placement.share(host)
    elif do == 'pause':
        placement.pause_host(host, who)
    elif do == 'resume':
        placement.resume_host(host)
    return snapshot()
