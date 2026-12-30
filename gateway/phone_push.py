"""Apple push for the Pantheon iPhone app: which phones asked for it, and sending to them.

The app hands over its APNs device token after connecting (``push.register``) and takes it back on sign-out
(``push.unregister``). Tokens are kept per profile in ``notify/pantheon-devices.json`` under the profile's home.
Sending needs an APNs auth key in config.yaml (``cron.routine_push_apns``); without one ``push.register``
answers ``registered: false`` and the app keeps to its own local notifications.

Apple requires HTTP/2, so a send runs ``curl --http2``; the signed token goes in on stdin, never in argv.
"""
from __future__ import annotations

import asyncio
import json
import logging
import re
import subprocess
import threading
import time
from functools import partial
from pathlib import Path

from persistence.core.errors import AuthorityRefusal
from utils.files import atomic_json_write, read_json_or_empty

logger = logging.getLogger(__name__)

DEVICES = Path('notify') / 'pantheon-devices.json'
HOSTS = {'sandbox': 'api.sandbox.push.apple.com', 'production': 'api.push.apple.com'}
MAX_DEVICES = 16
KEEP_SECONDS = 24 * 3600  # Apple holds an alert this long for a phone that is off or offline
RETRY_WAITS = (2, 5)
_TOKEN = re.compile(r'[0-9a-f]{64,200}')
_GONE = ('BadDeviceToken', 'Unregistered', 'DeviceTokenNotForTopic')
_lock = threading.Lock()


def _settings():
    """The complete ``cron.routine_push_apns`` block, or None when no key is set up."""
    from hermes_cli.config import load_config_readonly
    cron = load_config_readonly().get('cron')
    apns = cron.get('routine_push_apns') if isinstance(cron, dict) else None
    if not isinstance(apns, dict) or not all(apns.get(key) for key in ('key_path', 'key_id', 'team_id', 'topic')):
        return None
    return apns if Path(apns['key_path']).expanduser().is_file() else None


def _change(home, edit):
    path = Path(home) / DEVICES
    with _lock:
        devices = read_json_or_empty(path)
        edit(devices)
        path.parent.mkdir(parents=True, exist_ok=True)
        atomic_json_write(path, devices, mode=0o600)


def _add(home, token, environment):
    def edit(devices):
        devices[token] = {'environment': environment, 'at': time.time()}
        for old in sorted(devices, key=lambda key: devices[key]['at'])[:-MAX_DEVICES]:
            del devices[old]
    _change(home, edit)


def _drop(home, token):
    _change(home, lambda devices: devices.pop(token, None))


def _authorize(connection, params, allowed):
    if set(params) - allowed:
        raise AuthorityRefusal('invalid_params')
    if 'session:control' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    if connection.actor.profile_id != connection.authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    token = params.get('token')
    if not isinstance(token, str) or not _TOKEN.fullmatch(token):
        raise AuthorityRefusal('invalid_params', field='token')
    return token


async def register_rpc(connection, ref, params):
    token = _authorize(connection, params, {'profile', 'token', 'environment'})
    if params.get('environment') not in HOSTS:
        raise AuthorityRefusal('invalid_params', field='environment')
    if await asyncio.to_thread(_settings) is None:
        return {'registered': False}
    await asyncio.to_thread(_add, connection.authority.profile_id, token, params['environment'])
    return {'registered': True}


async def unregister_rpc(connection, ref, params):
    token = _authorize(connection, params, {'profile', 'token'})
    await asyncio.to_thread(_drop, connection.authority.profile_id, token)
    return {'registered': False}


def _post(token, environment, payload, bearer, topic, collapse=None):
    """One send. ``(status, Apple's reason)``; status 0 when Apple was not reached. Without *collapse* it is
    a silent push, which Apple only takes as a low-priority background one."""
    kind, priority = ('alert', 10) if collapse else ('background', 5)
    headers = (f'authorization: bearer {bearer}\napns-topic: {topic}\napns-push-type: {kind}\napns-priority: {priority}\n'
               f'apns-expiration: {int(time.time()) + KEEP_SECONDS}\n')
    if collapse:
        headers += f'apns-collapse-id: {collapse}\n'
    proc = subprocess.run(
        ['curl', '-sS', '--http2', '--max-time', '15', '-w', '\n%{http_code}', '-H', '@-', '--data-binary', payload,
         f'https://{HOSTS[environment]}/3/device/{token}'],
        input=headers, capture_output=True, text=True, encoding='utf-8', timeout=20, check=False)
    body, _, status = proc.stdout.rpartition('\n')
    try:
        reason = json.loads(body).get('reason', '')
    except ValueError:
        reason = proc.stderr.strip()[:200]
    return int(status) if status.isdigit() else 0, reason


def registered(home):
    """How many phones a push goes to."""
    devices = read_json_or_empty(Path(home) / DEVICES)
    return len(devices) if devices and _settings() else 0


def _send(home, payload, collapse=None):
    """Send *payload* to every registered phone. Returns how many Apple accepted it for."""
    devices = read_json_or_empty(Path(home) / DEVICES)
    apns = _settings() if devices else None
    if apns is None:
        return 0
    import jwt
    bearer = jwt.encode({'iss': apns['team_id'], 'iat': int(time.time())},
                        Path(apns['key_path']).expanduser().read_text(encoding='utf-8-sig'),
                        algorithm='ES256', headers={'kid': apns['key_id']})
    payload, accepted = json.dumps(payload), 0
    for token, device in devices.items():
        for wait in (*RETRY_WAITS, None):
            status, reason = _post(token, device['environment'], payload, bearer, apns['topic'], collapse)
            if wait is None or 0 < status < 500 and status != 429:
                break
            time.sleep(wait)
        if status == 200:
            accepted += 1
            continue
        logger.warning('Apple did not take a push (%s %s)', status, reason)
        if reason in _GONE:
            _drop(home, token)
    return accepted


def _alert_title(wire):
    """``Needs You: Project / Agent / Thread``. iOS shows the alert as sent, so it is laid out here."""
    title, thread, agent = wire['title'], wire.get('session_name'), wire.get('agent_name')
    if not agent or not thread or not title.endswith(thread):
        return title
    return title.removesuffix(thread) + ' / '.join(filter(None, (wire.get('project_name'), agent, thread)))


def send_notification(home, wire):
    """Alert every registered phone with one notification (``docs/notifications-contract.md``)."""
    category = 'needs_you_yes_no' if wire['answers'] else wire['kind']
    payload = {'aps': {'alert': {'title': _alert_title(wire), 'body': wire['body']}, 'sound': 'default',
                       'thread-id': wire['session_id'] or 'routines', 'category': category},
               'notification': wire}
    if wire['routine_id']:
        payload['routine'] = wire['routine_id']  # what the app opened a routine from before notifications
    return _send(home, payload, wire['id'])


def send_cleared(home, ids):
    """Silently tell every registered phone to remove these notifications."""
    return _send(home, {'aps': {'content-available': 1}, 'notification_cleared': ids})


def handlers(connection):
    return {'push.register': partial(register_rpc, connection),
            'push.unregister': partial(unregister_rpc, connection)}
