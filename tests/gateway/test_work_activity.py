"""The iPhone's one Live Activity: what it shows, when Apple is asked to update it, and when it ends."""
import asyncio
import json
from types import SimpleNamespace

import pytest

from gateway import phone_push, session_home_attention as attention, work_activity
from tests.gateway.test_phone_push import TOKEN, phone


def item(title, state, parts=()):
    return {'id': title, 'title': title, 'state': state, 'line': 'Now\n\ndoing it', 'parts': [{'state': part} for part in parts]}


def feed(*items):
    return {'work': list(items), 'headline': f'{len(items)} things'}


@pytest.fixture
def world(phone, monkeypatch):
    phone.actor.subject = 'me'
    sent, answers = [], []
    monkeypatch.setattr(attention, '_authorize', lambda connection: (connection.authority, connection.actor))
    monkeypatch.setattr(attention, 'watch', lambda authority: None)
    monkeypatch.setattr(attention, 'signature', lambda authority: len(json.dumps(phone.feed)))

    async def read(authority, owner):
        return phone.feed
    monkeypatch.setattr(attention, '_next_snapshot', read)

    def post(token, environment, payload, bearer, topic, collapse=None, activity=None):
        sent.append((json.loads(payload)['aps'], activity))
        return answers.pop(0) if answers else (200, '')
    monkeypatch.setattr(phone_push, '_post', post)
    clock = SimpleNamespace(now=1000.0)
    monkeypatch.setattr(work_activity, 'time', SimpleNamespace(monotonic=lambda: clock.now, time=lambda: clock.now))
    phone.sent, phone.answers, phone.clock = sent, answers, clock
    return phone


def look(world, *items, after=0):
    world.feed = feed(*items)
    world.clock.now += after
    asyncio.run(work_activity.look(world.authority))
    return len(world.sent)


def register(world, **extra):
    return asyncio.run(work_activity.register_rpc(world, None, {'token': TOKEN, 'environment': 'sandbox', **extra}))


def test_the_lock_screen_follows_the_list_without_flooding_apple(world):
    world.feed = feed()
    assert look(world, item('A', 'running')) == 0  # no activity on any phone
    assert register(world) == {'registered': True}
    work = item('A', 'running', ('done', 'running'))
    assert look(world, work) == 1
    aps, _ = world.sent[0]
    assert aps['event'] == 'update' and aps['content-state'] == {
        'headline': '1 things', 'needsYou': 0, 'running': 1, 'review': 0,
        'lines': [{'id': 'A', 'title': 'A', 'state': 'running', 'line': 'Now doing it', 'dots': ['done', 'running']}]}
    assert look(world, work, after=60) == 1  # nothing changed
    world.clock.now += 1
    assert look(world, item('A', 'running', ('done', 'done', 'running')), item('Done one', 'done')) == 2
    assert look(world, item('A', 'review', ('done',)), after=2) == 2  # held back
    assert look(world, item('A', 'review', ('done',)), after=work_activity._EVERY) == 3  # and not lost
    assert look(world, item('A', 'needs_you'), after=1) == 4  # never held back
    assert world.sent[-1][1] == 10


def test_an_empty_list_ends_the_activity_and_a_dead_token_is_forgotten(world):
    register(world)
    look(world, item('A', 'running'))
    look(world, item('A', 'done'), after=60)
    assert world.sent[-1][0]['event'] == 'end'
    assert look(world, item('B', 'running'), after=60) == 2
    register(world)
    world.answers.append((410, 'Unregistered'))
    look(world, item('B', 'running', ('running',)), after=60)
    assert look(world, item('C', 'running'), after=60) == 3
    register(world)
    assert register(world, ended=True) == {'registered': False}
    assert look(world, item('D', 'running'), after=60) == 3
