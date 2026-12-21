"""Routines that need the person (G5): one read for the Routines view, a push, and a phone notification.

``routines.snapshot`` is the dashboard's routine snapshot (``cron/routines.py``) for this profile, with each
row's ``needs_you`` completed from live state: a run waiting on an approval (``approval``) or a question
(``question``) joins the stored verdicts (``failed``, ``review``). Rows that need the person come first.
``routines.action`` runs the dashboard's actions (pause, resume, run, edit, keep, notify, dismiss, …) and
answers the new snapshot.

A watcher on the serving gateway looks every :data:`EVERY` seconds. A routine that newly needs the person is
pushed to every socket of the profile as ``routines.needs_you`` and, through Apple, to every iPhone that
registered (``gateway/phone_push.py``), app open or not. When no iPhone took it and no client says it is in the
foreground (``client.presence``), the existing phone notifier (``scripts/notify/hermes_notify.py --channels iphone`` in the
Hermes home: the Lookout app over APNs, else Home Assistant) is run once for it, unless config.yaml sets
``cron.routine_phone_notify: false``. What was notified is kept in
``state_meta`` (``routine_attention.v1``), so a restart does not notify again; the first look after this
feature ships only records what already needed the person.
"""
from __future__ import annotations

import asyncio
import json
import logging
import subprocess
import sys
import time
from functools import partial
from pathlib import Path

from persistence.core.errors import AuthorityRefusal
from utils.env import is_truthy_value

from gateway.session_persistence import authority_persistence

logger = logging.getLogger(__name__)

EVERY = 15.0
KEY = 'routine_attention.v1'
_NOTIFIER = Path('scripts') / 'notify' / 'hermes_notify.py'


# -- live waiting -------------------------------------------------------------------------------------

def _job_id(authority, sid):
    from gateway.config import Platform
    from gateway.session_local_recovery import local_adapter_map
    policy = local_adapter_map(authority)[Platform.LOCAL].policies.get(sid)
    if policy is None:
        return None
    job = json.loads(policy.request_json).get('cron_job') or {}
    return job.get('id') if isinstance(job, dict) else None


def waiting_routines(authority):
    """``{routine id: {kind, reason, session_id}}`` for cron runs held by an approval or a question."""
    from gateway.session_server_requests import open_requests
    store = authority_persistence(authority)
    found = {}
    for sid, live in list(authority.sessions.items()):
        try:
            generation = authority.executing.get(sid)
            approvals = live.controls.snapshot(sid, generation) if generation is not None else None
            questions = open_requests(live.event_stream, sid)
            if not approvals and not questions:
                continue
            row = store.sessions.get(sid)
            if row is None or row.source != 'cron' or not (routine := _job_id(authority, sid)):
                continue
            if approvals:
                found[routine] = {'kind': 'approval', 'reason': 'Waiting for your approval to continue.',
                                  'session_id': sid}
            else:
                found[routine] = {'kind': 'question', 'reason': 'Asked you a question and is waiting.',
                                  'session_id': sid}
        except Exception:  # health: allow BLE001 -- one odd session never hides the rest
            logger.debug('routine attention: could not read %s', sid, exc_info=True)
    return found


# -- one read ----------------------------------------------------------------------------------------

def _home(authority):
    return Path(authority.profile_id)


def snapshot(authority, *, action=None):
    """The routine snapshot for this profile with live ``needs_you`` merged in (``action``: apply first)."""
    from cron import routine_webhooks, routines
    from hermes_cli import web_server_routines as dashboard
    from hermes_cli.web_server_cron import _cron_store_scope
    home = _home(authority)
    with _cron_store_scope(home) as jobs:
        if action is not None:
            cron, webhooks = dashboard._inventory(jobs, home, None)
            dashboard._apply(home, jobs, cron, webhooks, action)
        cron = [job for job in jobs.list_jobs(True) if job['id'] != 'unknown']
        try:
            webhooks = routine_webhooks.inventory(home, None)
        except Exception:  # health: allow BLE001 -- the cron routines still show
            webhooks = []
        data = routines.snapshot(home, cron, webhooks)
    waiting = waiting_routines(authority)
    for row in data['routines']:
        live = waiting.get(row['id'])
        if live is not None:
            row['needs_you'] = {'kind': live['kind'], 'reason': live['reason'], 'at': time.time(),
                                'session_id': live['session_id']}
    data['routines'].sort(key=lambda row: row.get('needs_you') is None)
    data['needs_you_count'] = sum(1 for row in data['routines'] if row.get('needs_you'))
    return data


def _authorize(connection, params, allowed):
    if set(params) - allowed:
        raise AuthorityRefusal('invalid_params')
    if 'session:read' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    if connection.actor.profile_id != connection.authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')


async def snapshot_rpc(connection, ref, params):
    _authorize(connection, params, {'profile'})
    ensure_watcher(connection.authority)
    return await asyncio.to_thread(snapshot, connection.authority)


async def action_rpc(connection, ref, params):
    _authorize(connection, params, {'profile', 'action', 'id', 'value'})
    if 'session:control' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    from hermes_cli.web_server_routines import RoutineAction
    from pydantic import ValidationError
    try:
        body = RoutineAction.model_validate({key: params[key] for key in ('action', 'id', 'value') if key in params})
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    from fastapi import HTTPException
    try:
        data = await asyncio.to_thread(snapshot, connection.authority, action=body)
    except HTTPException as exc:
        raise AuthorityRefusal('not_found' if exc.status_code == 404 else 'invalid_params',
                               field='id', detail=str(exc.detail)) from exc
    except ValueError as exc:
        raise AuthorityRefusal('invalid_params', field='value', detail=str(exc)) from exc
    await look(connection.authority)
    return data


# -- presence ----------------------------------------------------------------------------------------

async def presence_rpc(connection, ref, params):
    """``client.presence {foreground}``: this client is (not) in front of the person right now."""
    if set(params) - {'foreground', 'profile'} or type(params.get('foreground')) is not bool:
        raise AuthorityRefusal('invalid_params', field='foreground')
    transport = connection.transport
    try:
        transport.pantheon_foreground = params['foreground']
        transport.pantheon_foreground_at = time.time()
    except AttributeError:
        raise AuthorityRefusal('invalid_params') from None
    ensure_watcher(connection.authority)
    return {'foreground': params['foreground']}


def anyone_looking(authority):
    return any(getattr(transport, 'pantheon_foreground', False) is True
               for transport in list(getattr(authority, 'events', {}).values()))


# -- watcher -----------------------------------------------------------------------------------------

def _key(routine, need):
    """What was already told. A failure is told once per failing streak (its run time is not part of
    the key, or every failed run would notify again); an ask once per key and reminder period."""
    kind = need['kind']
    if kind == 'ask':
        return f"{routine['id']}|ask|{need.get('key')}|{need.get('reminder') or 0}"
    return f"{routine['id']}|{kind}|{need.get('at') if kind == 'review' else ''}"


def notice(row):
    """``(subject, body)`` the person reads for a routine that needs them: plain words, never a slug,
    an exit code or raw output (``cron/plain_notice.py``)."""
    from cron import plain_notice
    need = row['needs_you']
    subject = need.get('subject') or row['name']
    body = need.get('body') or need['reason']
    subject, body, _plain = plain_notice.ensure(subject, body, title=row['name'])
    return subject, body


def _notifier(authority):
    from hermes_constants import get_hermes_home
    for home in (_home(authority), Path(get_hermes_home())):
        script = home / _NOTIFIER
        if script.is_file():
            return script
    return None


def _phone_enabled():
    """``cron.routine_phone_notify`` in this profile's config.yaml (on unless set false)."""
    from hermes_cli.config import load_config_readonly
    cron = load_config_readonly().get('cron')
    return not isinstance(cron, dict) or is_truthy_value(cron.get('routine_phone_notify'), default=True)


def tell_phone(authority, title, why, group, looking):
    """The Pantheon app over Apple push, else (nobody looking) the profile's notifier script."""
    from gateway import phone_push
    if not _phone_enabled():
        return 'off'
    try:
        if accepted := phone_push.send_routine(_home(authority), title, why, group):
            return f'pushed to {accepted}'
    except Exception:  # health: allow BLE001 -- the notifier script is still there
        logger.warning('routine %s: Apple push failed', group, exc_info=True)
    return 'someone is looking' if looking else notify_phone(authority, title, why, group)


def notify_phone(authority, title, why, group):
    """Run the profile's phone notifier once. Returns its verdict text, or None without a notifier."""
    script = _notifier(authority)
    if script is None:
        return None
    proc = subprocess.run([sys.executable, str(script), '--title', title, '--why', why, '--channels', 'iphone',
                           '--group', group, '--level', 'alert'], capture_output=True, text=True, timeout=45, check=False)
    return (proc.stdout or proc.stderr or '').strip()[:200]


def _push(authority, payload):
    frame = {"jsonrpc": "2.0", "method": "event", "params": {
        "type": "routines.needs_you", "session_id": "", "payload": payload}}
    seen = set()
    for transport in list(getattr(authority, 'events', {}).values()):
        if transport is None or id(transport) in seen:
            continue
        seen.add(id(transport))
        try:
            transport.write(frame)
        except Exception:  # health: allow BLE001 -- one wedged peer must not stall the rest
            logger.debug('routines.needs_you push failed', exc_info=True)


def _remembered(store):
    raw = store.state_meta.get(KEY)
    if raw is None:
        return None
    try:
        return set(json.loads(raw))
    except ValueError:
        return set()


async def look(authority):
    """One pass: push and notify what newly needs the person. Returns the new needs."""
    from gateway.session_runtime_workers import tracked_write
    try:
        data = await asyncio.to_thread(snapshot, authority)
    except Exception:  # health: allow BLE001 -- a broken jobs file must not stop the next look
        logger.debug('routine attention: snapshot failed', exc_info=True)
        return []
    store = authority_persistence(authority)
    needing = {_key(row, row['needs_you']): row for row in data['routines'] if row.get('needs_you')}
    known = await asyncio.to_thread(_remembered, store)
    fresh = [] if known is None else [row for key, row in needing.items() if key not in known]
    if known is None or set(needing) != known:
        await tracked_write(authority, partial(store.state_meta.set, KEY, json.dumps(sorted(needing))))
    looking = anyone_looking(authority)
    for row in fresh:
        need = row['needs_you']
        subject, body = notice(row)
        # ``name``/``reason`` are what older clients show as the notification's title and text.
        payload = {'routine_id': row['id'], 'name': subject, 'reason': body, 'title': row['name'],
                   'subject': subject, 'body': body, 'kind': need['kind'], 'key': need.get('key'),
                   'actions': need.get('actions') or [], 'at': need.get('at'),
                   'session_id': need.get('session_id'), 'needs_you_count': data['needs_you_count']}
        _push(authority, payload)
        try:
            verdict = await asyncio.to_thread(tell_phone, authority, subject, body, row['id'], looking)
            logger.info('routine %s needs you (%s): phone %s', row['id'], need['kind'], verdict or 'no notifier')
        except Exception:  # health: allow BLE001 -- the push already reached open clients
            logger.warning('routine %s: phone notification failed', row['id'], exc_info=True)
    return fresh


async def _watch(authority):
    while not (getattr(authority, 'retiring', False) or getattr(authority, 'retired', False)):
        await look(authority)
        await asyncio.sleep(EVERY)


def ensure_watcher(authority):
    """Start the watcher once per serving authority (never in a test double without a running runner)."""
    if not getattr(getattr(authority, 'runner', None), '_running', False):
        return
    task = authority.__dict__.get('_routine_attention_task')
    if task is not None and not task.done():
        return
    try:
        authority._routine_attention_task = asyncio.get_running_loop().create_task(
            _watch(authority), name='routine-attention')
    except RuntimeError:
        return


def start_watchers(runner):
    """At gateway start, for every served profile: with no client connected nothing else would look."""
    from gateway.run import _profile_runtime_scope
    from gateway.session_authorities import serving_authorities
    for authority in serving_authorities(runner):
        with _profile_runtime_scope(_home(authority), hydrate_secrets=False):  # the task keeps this scope
            ensure_watcher(authority)


def handlers(connection):
    ensure_watcher(connection.authority)
    return {'routines.snapshot': partial(snapshot_rpc, connection),
            'routines.action': partial(action_rpc, connection),
            'client.presence': partial(presence_rpc, connection)}
