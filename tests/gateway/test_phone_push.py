"""Routine alerts through Apple push: registering a phone, sending, and what happens when Apple refuses."""
import asyncio
import json
from types import SimpleNamespace

import pytest

from gateway import notifications, phone_push, routine_attention
from persistence.core.errors import AuthorityRefusal

TOKEN = 'ab' * 32


@pytest.fixture
def phone(tmp_path, monkeypatch):
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    key = tmp_path / 'key.p8'
    key.write_bytes(ec.generate_private_key(ec.SECP256R1()).private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    apns = {'key_path': str(key), 'key_id': 'KEY', 'team_id': 'TEAM', 'topic': 'app'}
    monkeypatch.setattr('hermes_cli.config.load_config_readonly', lambda: {'cron': {'routine_push_apns': apns}})
    monkeypatch.setattr(phone_push, 'RETRY_WAITS', (0, 0))
    actor = SimpleNamespace(capabilities={'session:control'}, profile_id=str(tmp_path))
    return SimpleNamespace(actor=actor, authority=SimpleNamespace(profile_id=str(tmp_path)), apns=apns)


def _register(connection, **params):
    return asyncio.run(phone_push.register_rpc(connection, None, {'token': TOKEN, 'environment': 'sandbox', **params}))


def _devices(connection):
    return phone_push.read_json_or_empty(f'{connection.authority.profile_id}/{phone_push.DEVICES}')


def _apple(monkeypatch, *answers):
    sent, left = [], list(answers)

    def post(token, environment, payload, bearer, topic, collapse):
        sent.append((token, environment, json.loads(payload), topic, collapse))
        return left.pop(0)
    monkeypatch.setattr(phone_push, '_post', post)
    return sent


WIRE = {'id': 'n_1', 'kind': 'needs_you', 'title': 'Needs You: Backup', 'body': 'Sign in again.', 'answers': [],
        'session_id': None, 'routine_id': 'r1'}


def test_a_notification_reaches_a_registered_phone_and_a_clear_is_silent(phone, monkeypatch):
    assert _register(phone) == {'registered': True}
    home = phone.authority.profile_id
    sent = _apple(monkeypatch, (0, 'timeout'), (200, ''), (200, ''))  # a blip is retried
    assert phone_push.send_notification(home, WIRE) == 1
    token, environment, payload, topic, collapse = sent[-1]
    assert (len(sent), token, environment, topic, collapse) == (2, TOKEN, 'sandbox', 'app', 'n_1')
    assert payload['aps']['alert'] == {'title': 'Needs You: Backup', 'body': 'Sign in again.'}
    assert payload['aps']['category'] == 'needs_you' and payload['routine'] == 'r1' and payload['notification'] == WIRE
    assert phone_push.send_cleared(home, ['n_1']) == 1
    assert sent[-1][2:] == ({'aps': {'content-available': 1}, 'notification_cleared': ['n_1']}, 'app', None)


@pytest.mark.parametrize('collapse, kind, priority', [('n_1', 'alert', 10), (None, 'background', 5)])
def test_apple_is_told_which_kind_of_push_it_is(monkeypatch, collapse, kind, priority):
    ran = []
    monkeypatch.setattr(phone_push.subprocess, 'run', lambda argv, **kwargs: ran.append(kwargs['input']) or
                        SimpleNamespace(stdout='\n200', stderr=''))
    assert phone_push._post(TOKEN, 'sandbox', '{}', 'signed', 'app', collapse)[0] == 200
    headers = dict(line.split(': ', 1) for line in ran[0].splitlines())
    assert (headers['apns-push-type'], headers['apns-priority'], headers['apns-topic']) == (kind, str(priority), 'app')
    assert headers.get('apns-collapse-id') == collapse


def test_a_phone_apple_no_longer_knows_is_dropped(phone, monkeypatch):
    _register(phone)
    _apple(monkeypatch, (410, 'Unregistered'))
    assert phone_push.send_notification(phone.authority.profile_id, WIRE) == 0
    assert _devices(phone) == {}


def test_a_wrong_key_keeps_the_phone(phone, monkeypatch):
    _register(phone)
    _apple(monkeypatch, (403, 'InvalidProviderToken'))
    assert phone_push.send_notification(phone.authority.profile_id, WIRE) == 0
    assert list(_devices(phone)) == [TOKEN]


def test_registering_is_checked_and_undone_on_sign_out(phone):
    for bad in ({'token': '../x'}, {'environment': 'other'}, {'extra': 1}):
        with pytest.raises(AuthorityRefusal):
            _register(phone, **bad)
    _register(phone)
    asyncio.run(phone_push.unregister_rpc(phone, None, {'token': TOKEN}))
    assert _devices(phone) == {}
    phone.apns['key_id'] = ''  # no key set up: the app must keep its own notifications
    assert _register(phone) == {'registered': False} and _devices(phone) == {}
    phone.actor.capabilities = {'session:read'}
    with pytest.raises(AuthorityRefusal):
        _register(phone)


def test_the_watcher_starts_with_the_gateway_not_with_the_first_client(tmp_path, monkeypatch):
    looked, seen = [], asyncio.Event()

    async def look(authority):
        looked.append(authority)
        seen.set()
    monkeypatch.setattr(routine_attention, 'look', look)
    monkeypatch.setattr(notifications, 'look', look)

    async def boot():
        runner = SimpleNamespace(_running=True)
        runner.session_authority = authority = SimpleNamespace(runner=runner, profile_id=str(tmp_path))
        routine_attention.start_watchers(runner)
        await asyncio.wait_for(seen.wait(), timeout=5)
        authority._routine_attention_task.cancel()
        authority._notifications_task.cancel()
        return authority
    authority = asyncio.run(boot())
    assert looked and all(one is authority for one in looked)
