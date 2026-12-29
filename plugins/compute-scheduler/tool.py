"""``compute_queue``: agents submit, list, check and cancel work that needs one of the user's computers."""
from datetime import datetime
import json
import time
from zoneinfo import ZoneInfo

from . import store, watcher, windows

NAME, TOOLSET = 'compute_queue', 'compute'
SCHEMA = {
    'name': NAME,
    'description': (
        "Queue work that needs one of the user's computers (Archie: GPU, heavy builds, its desktop). Use it instead of "
        'running heavy work over ssh. The job runs unattended when that computer is free, is watched, retried on failure, '
        'and you are messaged in this chat when it finishes or needs you, so do not poll. '
        'Work that waits for a job is not finished: call desktop_project complete only after its result is in. '
        'actions: submit, list, status, cancel, hours (show when each host is free).'),
    'parameters': {
        'type': 'object',
        'properties': {
            'action': {'type': 'string', 'enum': ['submit', 'list', 'status', 'cancel', 'hours']},
            'job': {'type': 'string', 'description': 'status, cancel: the job ID.'},
            'title': {'type': 'string', 'description': 'What it does, in a few words.'},
            'host': {'type': 'string', 'description': 'archie (default), sonnet or haiku.'},
            'command': {'type': 'string', 'description': 'A bash script. It starts in the home folder; print progress.'},
            'from_here': {'type': 'boolean', 'description':
                          'Run the command on this machine because it drives the host itself (lane verify, archie.sh).'},
            'resources': {'type': 'array', 'items': {'type': 'string', 'enum': list(store.RESOURCES)},
                          'description': 'What it needs. gpu and desktop are never shared.'},
            'exclusive': {'type': 'boolean', 'description': 'Nothing else may run on the host beside it.'},
            'minutes': {'type': 'integer', 'description': 'Expected length. It is stopped at twice this.'},
            'deadline': {'type': 'string', 'description': "ISO time it must be finished by, in the host's time zone."},
            'checkpoint': {'type': 'boolean', 'description':
                           'It saves its progress on SIGTERM and resumes when run again, so it may span several windows.'},
            'if_it_does_not_fit': {'type': 'string', 'enum': list(store.FALLBACKS), 'description':
                                   'wait for hours it fits (default), run on other_host, split into steps, or tell you.'},
            'other_host': {'type': 'string', 'description': 'Also used for a retry, and when the host stays unavailable.'},
            'steps': {'type': 'array', 'description': 'For split: the same work as ordered parts.', 'items': {
                'type': 'object', 'properties': {'command': {'type': 'string'}, 'minutes': {'type': 'integer'}},
                'required': ['command', 'minutes']}},
            'user_asked': {'type': 'string', 'description':
                           'Only when the user himself, in this chat, asked to run this outside the free hours: his exact '
                           'words. They are checked against his messages and recorded. Never set it on your own judgment.'},
        },
        'required': ['action'],
    },
}


def describe(row, tz):
    shown = {'job': row['id'], 'title': row['title'], 'host': row['host'], 'state': row['state'], 'note': row['note'],
             'minutes': row['seconds'] // 60}
    if row['started']:
        shown['started'] = watcher.clock(row['started'], tz)
    if row['asked']:
        shown['user_asked'] = row['asked']
    return shown


def _minutes(value):
    if isinstance(value, bool) or not isinstance(value, int) or not 1 <= value <= 7 * 1440:
        raise ValueError('minutes must be a whole number of at least 1')
    return value


def _text(value, name):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f'{name} is required')
    return value.strip()


def _submit(db, args, turn, owner, now):
    host = store.host(db, args.get('host') or 'archie')
    resources = sorted(set(args.get('resources') or ['cpu']))
    fallback = args.get('if_it_does_not_fit') or 'wait'
    if not set(resources) <= set(store.RESOURCES) or fallback not in store.FALLBACKS:
        raise ValueError(f'resources are {", ".join(store.RESOURCES)}; if_it_does_not_fit is {", ".join(store.FALLBACKS)}')
    other = store.host(db, args['other_host'])['name'] if args.get('other_host') else None
    if fallback == 'other_host' and other in (None, host['name']):
        raise ValueError('other_host must name a different host')
    steps = [{'command': _text(step.get('command'), 'command'), 'minutes': _minutes(step.get('minutes'))}
             for step in args.get('steps') or ()]
    if fallback == 'split' and len(steps) < 2:
        raise ValueError('split needs at least two steps')
    deadline = None
    if args.get('deadline'):
        moment = datetime.fromisoformat(args['deadline'])
        deadline = (moment if moment.tzinfo else moment.replace(tzinfo=ZoneInfo(host['tz']))).timestamp()
    from gateway.compute_watch import person_said  # gateway modules load with the first call, not with the plugin
    asked = ' '.join(str(args.get('user_asked') or '').split()) or None
    if asked and (turn is None or not person_said(*turn, asked)):
        raise ValueError('user_asked must be the exact words (three or more) of a message the user sent in this chat. '
                         'A request relayed by another agent does not count: leave it out and the job waits for the free hours.')
    return store.add(
        db, now, title=_text(args.get('title'), 'title')[:120], host=host['name'], command=_text(args.get('command'), 'command'),
        steps=json.dumps(steps) if steps else None, from_here=int(bool(args.get('from_here'))),
        resources=json.dumps(resources), exclusive=int(bool(args.get('exclusive'))), seconds=_minutes(args.get('minutes')) * 60,
        checkpoint=int(bool(args.get('checkpoint'))), deadline=deadline, fallback=fallback, other_host=other, owner=owner,
        asked=asked)


def _when(db, row, now):
    host = store.host(db, row['host'])
    if row['asked']:
        return 'It starts as soon as the computer can take it: the user asked for it.'
    plan = windows.plan(windows.spans(host['hours'], host['tz'], now), now, seconds=row['seconds'],
                        checkpoint=row['checkpoint'], deadline=row['deadline'])
    if plan.at is None and row['fallback'] == 'wait':
        return f'It never fits the hours {host["name"]} is free ({host["hours"]}): it will be handed back to you.'
    if not plan.fits and row['fallback'] != 'wait':
        return f'It does not fit the hours {host["name"]} is free ({host["hours"]}), so its fallback applies: {row["fallback"]}.'
    if plan.at > now:
        return f'Held until {watcher.clock(plan.at, host["tz"])}, when {host["name"]} is free.'
    return f'{host["name"]} is free: it starts within a minute unless the user or another job is using it.'


def _queued(db, args, turn, owner, now):
    row = store.job(db, _submit(db, args, turn, owner, now))
    return {**describe(row, store.host(db, row['host'])['tz']), 'when': _when(db, row, now)}


def _listed(db, args, turn, owner, now):
    recent = db.execute('SELECT * FROM jobs WHERE owner IS ? AND ended>? ORDER BY ended DESC LIMIT 10', (owner, now - 86400))
    return {'jobs': [describe(row, store.host(db, row['host'])['tz']) for row in [*store.jobs(db, *store.OPEN), *recent]]}


def _hours(db, args, turn, owner, now):
    return {'hosts': {row['name']: f'{row["hours"]} ({row["tz"]})' for row in db.execute('SELECT * FROM hosts')}}


def _status(db, args, turn, owner, now):
    row = store.job(db, _text(args.get('job'), 'job'))
    if row['owner'] == owner or _may_lead(turn):  # another thread's look settles nothing
        store.settle(db, row['id'])
    tz = store.host(db, row['host'])['tz']
    events = db.execute('SELECT at, what FROM events WHERE job=? ORDER BY seq DESC LIMIT 12', (row['id'],)).fetchall()
    return {**describe(row, tz), 'output': row['tail'],
            'history': [f'{watcher.clock(event["at"], tz)}: {event["what"]}' for event in reversed(events)]}


def _cancelled(db, args, turn, owner, now):
    row = store.job(db, _text(args.get('job'), 'job'))
    if row['owner'] != owner and not _may_lead(turn):
        raise ValueError('Only the chat that queued a job, a Project Manager or the main agent can cancel it.')
    store.cancel(db, row['id'], now, 'its agent')
    return _status(db, args, turn, owner, now)


def _may_lead(turn):
    from gateway.compute_watch import leads
    return turn is not None and leads(*turn)


_ACTIONS = {'submit': _queued, 'list': _listed, 'status': _status, 'cancel': _cancelled, 'hours': _hours}


def compute_queue(args, task_id=None, session_id=None, **_ids):
    from gateway.local_desktop_ui import project_turn
    turn = project_turn(task_id)
    try:
        run = _ACTIONS.get(args.get('action'))
        if run is None:
            raise ValueError(f'action is one of {", ".join(_ACTIONS)}')
        with store.opened() as db:
            result = run(db, args, turn, turn[1] if turn else session_id, time.time())
        if turn and args['action'] == 'submit':
            from gateway.compute_watch import hold
            hold(*turn)  # this turn may end before the watcher's next pass
    except ValueError as exc:
        return json.dumps({'success': False, 'error': str(exc)})
    return json.dumps({'success': True, **result})
