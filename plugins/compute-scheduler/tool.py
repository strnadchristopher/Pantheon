"""``compute_queue``: agents submit, list, check and cancel work that needs one of the user's computers."""
from datetime import datetime
import json
import time
from zoneinfo import ZoneInfo

from . import opening, store, windows

NAME, TOOLSET = 'compute_queue', 'compute'
ACTIONS = ('submit', 'list', 'status', 'cancel', 'hours', 'available', 'unavailable', 'end_override')
SCHEMA = {
    'name': NAME,
    'description': (
        "Queue work that needs one of the user's computers (Archie: GPU, heavy builds, its desktop). Use it instead of "
        'running heavy work over ssh. The job runs unattended when that computer is free, is watched, retried on failure, '
        'and you are messaged in this chat when it finishes or needs you, so do not poll. '
        'Work that waits for a job is not finished: call desktop_project complete only after its result is in. '
        'actions: submit, list, status, cancel, hours (when each host is free). When the user says a host is available '
        'or not, the main agent records it: available, unavailable (with until, or until further notice without it), '
        'end_override (back to the weekly hours).'),
    'parameters': {
        'type': 'object',
        'properties': {
            'action': {'type': 'string', 'enum': list(ACTIONS)},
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
            'until': {'type': 'string', 'description':
                      "available, unavailable: ISO time it ends, in the host's time zone. Only when he gave one."},
            'user_asked': {'type': 'string', 'description':
                           'His exact words, only when the user himself, in this chat, asked to run this outside the free '
                           'hours, or said a host is available or not. They are checked against his messages and recorded. Never set it on your own judgment.'},
        },
        'required': ['action'],
    },
}


def describe(row, tz):
    shown = {'job': row['id'], 'title': row['title'], 'host': row['host'], 'state': row['state'], 'note': row['note'],
             'minutes': row['seconds'] // 60}
    if row['started']:
        shown['started'] = opening.clock(row['started'], tz)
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


def _moment(value, host):
    moment = datetime.fromisoformat(value)
    return (moment if moment.tzinfo else moment.replace(tzinfo=ZoneInfo(host['tz']))).timestamp()


def _his_words(args, turn):
    from gateway.compute_watch import person_said  # gateway modules load with the first call, not with the plugin
    asked = ' '.join(str(args.get('user_asked') or '').split()) or None
    if asked and (turn is None or not person_said(*turn, asked)):
        raise ValueError('user_asked must be the exact words (three or more, or a whole message) the user sent in this '
                         'chat. A request relayed by another agent does not count: a job without it waits for the free hours.')
    return asked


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
        deadline = _moment(args['deadline'], host)
    asked = _his_words(args, turn)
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
    said = store.override(db, host['name'], now)
    if said and not said['available'] and said['until'] is None:
        return f'The user closed {host["name"]} until further notice ("{said["words"]}").'
    plan = windows.plan(store.free(db, host, now), now, seconds=row['seconds'],
                        checkpoint=row['checkpoint'], deadline=row['deadline'])
    if plan.at is None and row['fallback'] == 'wait':
        return f'It never fits the hours {host["name"]} is free ({host["hours"]}): it will be handed back to you.'
    if not plan.fits and row['fallback'] != 'wait':
        return f'It does not fit the hours {host["name"]} is free ({host["hours"]}), so its fallback applies: {row["fallback"]}.'
    if plan.at > now:
        return f'Held until {opening.clock(plan.at, host["tz"])}, when {host["name"]} is free.'
    return f'{host["name"]} is free: it starts within a minute unless the user or another job is using it.'


def _queued(db, args, turn, owner, now):
    row = store.job(db, _submit(db, args, turn, owner, now))
    return {**describe(row, store.host(db, row['host'])['tz']), 'when': _when(db, row, now)}


def _listed(db, args, turn, owner, now):
    recent = db.execute('SELECT * FROM jobs WHERE owner IS ? AND ended>? ORDER BY ended DESC LIMIT 10', (owner, now - 86400))
    return {'jobs': [describe(row, store.host(db, row['host'])['tz']) for row in [*store.jobs(db, *store.OPEN), *recent]]}


def _hours(db, args, turn, owner, now):
    return {'hosts': {row['name']: _shown(db, row, now) for row in db.execute('SELECT * FROM hosts')}}


def _shown(db, host, now):
    said = store.override(db, host['name'], now)
    shown = {'now': opening.availability(db, host, now), 'weekly_hours': f'{host["hours"]} ({host["tz"]})'}
    return {**shown, 'override': f'"{said["words"]}", set by {said["who"]} {opening.clock(said["at"], host["tz"])}'} if said else shown


def _overridden(db, args, turn, owner, now):
    """Opening a computer takes his own words. So does closing it: either way the pane shows them back to him."""
    if not _may_lead(turn):
        raise ValueError('Only the main agent or a Project Manager records what the user said about a computer.')
    host = store.host(db, _text(args.get('host'), 'host'))
    words = _text(_his_words(args, turn), 'user_asked')
    until = _moment(args['until'], host) if args.get('until') else None
    from gateway.compute_watch import lead_name
    store.set_override(db, host['name'], now, available=args['action'] == 'available', until=until,
                       who=lead_name(*turn), words=words)
    return {'host': host['name'], **_shown(db, host, now)}


def _override_ended(db, args, turn, owner, now):
    host = store.host(db, _text(args.get('host'), 'host'))
    said = store.override(db, host['name'], now)
    if not _may_lead(turn) or (said and not said['available'] and not _his_words(args, turn)):
        raise ValueError('Only the main agent or a Project Manager ends an override, and reopening a computer the user '
                         'closed takes his own words in user_asked.')
    store.end_override(db, host['name'])
    return {'host': host['name'], **_shown(db, host, now)}


def _status(db, args, turn, owner, now):
    row = store.job(db, _text(args.get('job'), 'job'))
    if row['owner'] == owner or _may_lead(turn):  # another thread's look settles nothing
        store.settle(db, row['id'])
    tz = store.host(db, row['host'])['tz']
    events = db.execute('SELECT at, what FROM events WHERE job=? ORDER BY seq DESC LIMIT 12', (row['id'],)).fetchall()
    return {**describe(row, tz), 'output': row['tail'],
            'history': [f'{opening.clock(event["at"], tz)}: {event["what"]}' for event in reversed(events)]}


def _cancelled(db, args, turn, owner, now):
    row = store.job(db, _text(args.get('job'), 'job'))
    if row['owner'] != owner and not _may_lead(turn):
        raise ValueError('Only the chat that queued a job, a Project Manager or the main agent can cancel it.')
    store.cancel(db, row['id'], now, 'its agent')
    return _status(db, args, turn, owner, now)


def _may_lead(turn):
    from gateway.compute_watch import leads
    return turn is not None and leads(*turn)


_ACTIONS = dict(zip(ACTIONS, (_queued, _listed, _status, _cancelled, _hours, _overridden, _overridden, _override_ended)))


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
