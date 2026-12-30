"""The Compute pane: the free hours, what runs, what is next. Loaded by path in its own process, so it imports the
plugin's modules by package name."""
from importlib import import_module
import time

from hermes_cli.native_plugin_ui import button, column, data, heading, local, node, text

store = import_module('plugins.compute-scheduler.store')
watcher = import_module('plugins.compute-scheduler.watcher')
windows = import_module('plugins.compute-scheduler.windows')
HOST = 'archie'


def register(ctx):
    """The tool is registered by the package."""


def snapshot(now):
    with store.opened() as db:
        hosts = [_host(db, row, now) for row in db.execute('SELECT * FROM hosts ORDER BY name<>?, rowid', (HOST,))]
        recent = db.execute("SELECT * FROM jobs WHERE state NOT IN ('queued','running') ORDER BY ended DESC LIMIT 5")
        return {'hours': store.host(db, HOST)['hours'], 'hosts': hosts,
                'running': [_row(row) for row in store.jobs(db, 'running')],
                'queued': [_row(row) for row in store.jobs(db, 'queued')], 'recent': [_row(row) for row in recent]}


def _host(db, host, now):
    said = store.override(db, host['name'], now)
    return {'name': host['name'], 'state': watcher.availability(db, host, now),
            'override': f'You said "{said["words"]}". Set by {said["who"]}, {watcher.clock(said["at"], host["tz"])}.' if said else None}


def _row(row):
    return {key: row[key] for key in ('id', 'title', 'host', 'state', 'note', 'asked')}


def load(view):
    return [data(snapshot(time.time()))]


def _job(row, *buttons):
    detail = f'{row["host"].capitalize()} · {row["note"] or row["state"]}' + (' · you asked for it' if row['asked'] else '')
    return column(f'job/{row["id"]}', text(f'title/{row["id"]}', row['title']), text(f'note/{row["id"]}', detail),
                  *([node(f'actions/{row["id"]}', 'Row', children=list(buttons))] if buttons else []))


def _section(key, title, rows, *names):
    labels = {'now': 'Run now', 'cancel': 'Cancel'}
    return [heading(key, title), *(_job(row, *(button(f'{name}/{row["id"]}', labels[name], name, row['id']) for name in names
                                              if not (name == 'now' and row['asked']))) for row in rows)] if rows else []


def _computer(host, *rest):
    name, said = host['name'], host['override']
    return [heading(f'host/{name}', name.capitalize()), text(f'state/{name}', host['state']),
            *([text(f'override/{name}', said), button(f'end/{name}', 'End, back to weekly hours', 'end', name)] if said else []),
            *rest]


def render(view):
    shown = view['data'] or snapshot(time.time())
    hours = view['local'].get('hours', shown['hours'])
    error = view['local'].get('error')
    empty = [] if shown['running'] or shown['queued'] else [text('empty', 'Nothing is queued.')]
    first, *others = shown['hosts']
    weekly = [node('hours', {'Input': {'value': hours, 'multiline': False}}, 'Free hours, like Sun-Fri 02:00-16:00',
                   action={'name': 'hours', 'value': None}),
              *([text('error', error)] if error else []),
              *([button('save', 'Save hours', 'save')] if hours != shown['hours'] else [])]
    return column('compute', *_computer(first, *weekly), *(part for host in others for part in _computer(host)),
                  *_section('running', 'Running', shown['running'], 'cancel'),
                  *_section('queued', 'Next', shown['queued'], 'now', 'cancel'), *empty,
                  *_section('recent', 'Recent', shown['recent']))


def _save_hours(db, view, value, now):
    hours = ' '.join(str(view['local'].get('hours') or '').split())
    windows.parse(hours)
    db.execute('UPDATE hosts SET hours=? WHERE name=?', (hours, HOST))


_HANDLERS = {
    'save': _save_hours,
    'cancel': lambda db, view, value, now: store.cancel(db, value['payload'], now, 'the user'),
    'end': lambda db, view, value, now: store.end_override(db, value['payload']),
    'now': lambda db, view, value, now: store.ask_now(db, value['payload'], now, 'pressed Run now'),
}


def act(view, action):
    now, value = time.time(), action['value'] or {}
    if action['name'] == 'hours':
        return [local('hours', value['value']), local('error', None)]
    try:
        with store.opened() as db:
            handler = _HANDLERS.get(action['name'])
            if handler is None:
                raise ValueError('Unknown action')
            handler(db, view, value, now)
    except ValueError as exc:
        return [local('error', str(exc)), data(snapshot(now))]
    shown = snapshot(now)
    return [local('hours', shown['hours']), local('error', None), data(shown)]
