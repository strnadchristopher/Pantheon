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
        host = store.host(db, HOST)
        free = windows.spans(host['hours'], host['tz'], now)
        if free and free[0].start <= now:
            state = f'Free for agents until {watcher.clock(free[0].end, host["tz"])}'
        else:
            state = f'Yours until {watcher.clock(free[0].start, host["tz"])}' if free else 'No free hours set'
        recent = db.execute("SELECT * FROM jobs WHERE state NOT IN ('queued','running') ORDER BY ended DESC LIMIT 5")
        return {'hours': host['hours'], 'state': state,
                'running': [_row(row) for row in store.jobs(db, 'running')],
                'queued': [_row(row) for row in store.jobs(db, 'queued')], 'recent': [_row(row) for row in recent]}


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


def render(view):
    shown = view['data'] or snapshot(time.time())
    hours = view['local'].get('hours', shown['hours'])
    error = view['local'].get('error')
    empty = [] if shown['running'] or shown['queued'] else [text('empty', 'Nothing is queued.')]
    return column('compute', heading('title', HOST.capitalize()), text('state', shown['state']),
                  node('hours', {'Input': {'value': hours, 'multiline': False}}, 'Free hours, like Sun-Fri 02:00-16:00',
                       action={'name': 'hours', 'value': None}),
                  *([text('error', error)] if error else []),
                  *([button('save', 'Save hours', 'save')] if hours != shown['hours'] else []),
                  *_section('running', 'Running', shown['running'], 'cancel'),
                  *_section('queued', 'Next', shown['queued'], 'now', 'cancel'), *empty,
                  *_section('recent', 'Recent', shown['recent']))


def act(view, action):
    now, value = time.time(), action['value'] or {}
    if action['name'] == 'hours':
        return [local('hours', value['value']), local('error', None)]
    try:
        with store.opened() as db:
            if action['name'] == 'save':
                hours = ' '.join(str(view['local'].get('hours') or '').split())
                windows.parse(hours)
                db.execute('UPDATE hosts SET hours=? WHERE name=?', (hours, HOST))
            elif action['name'] == 'cancel':
                store.cancel(db, value['payload'], now, 'the user')
            elif action['name'] == 'now':
                store.ask_now(db, value['payload'], now, 'pressed Run now')
            else:
                raise ValueError('Unknown action')
    except ValueError as exc:
        return [local('error', str(exc)), data(snapshot(now))]
    shown = snapshot(now)
    return [local('hours', shown['hours']), local('error', None), data(shown)]
