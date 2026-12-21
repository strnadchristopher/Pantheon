"""Routine alerts through Apple push: registering a phone, sending, and what happens when Apple refuses."""
import asyncio
import json
from types import SimpleNamespace

import pytest

from gateway import phone_push, routine_attention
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


def test_a_registered_phone_is_alerted_even_while_someone_is_at_the_desk(phone, monkeypatch):
    assert _register(phone) == {'registered': True}
    sent = _apple(monkeypatch, (0, 'timeout'), (200, ''))  # a blip is retried
    monkeypatch.setattr(routine_attention, 'notify_phone', lambda *args: pytest.fail('told twice'))
    assert routine_attention.tell_phone(phone.authority, 'Title', 'Why', 'r1', True) == 'pushed to 1'
    token, environment, payload, topic, collapse = sent[-1]
    assert (len(sent), token, environment, topic, collapse) == (2, TOKEN, 'sandbox', 'app', 'routine-r1')
    assert payload['routine'] == 'r1' and payload['aps']['alert'] == {'title': 'Title', 'body': 'Why'}


def test_a_phone_apple_no_longer_knows_is_dropped_and_the_notifier_takes_over(phone, monkeypatch):
    _register(phone)
    _apple(monkeypatch, (410, 'Unregistered'))
    monkeypatch.setattr(routine_attention, 'notify_phone', lambda *args: 'sent')
    assert routine_attention.tell_phone(phone.authority, 'Title', 'Why', 'r1', False) == 'sent'
    assert _devices(phone) == {}


def test_a_wrong_key_keeps_the_phone(phone, monkeypatch):
    _register(phone)
    _apple(monkeypatch, (403, 'InvalidProviderToken'))
    assert phone_push.send_routine(phone.authority.profile_id, 'T', 'W', 'r1') == 0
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

    async def boot():
        runner = SimpleNamespace(_running=True)
        runner.session_authority = authority = SimpleNamespace(runner=runner, profile_id=str(tmp_path))
        routine_attention.start_watchers(runner)
        await asyncio.wait_for(seen.wait(), timeout=5)
        authority._routine_attention_task.cancel()
        return authority
    assert looked == [asyncio.run(boot())]
