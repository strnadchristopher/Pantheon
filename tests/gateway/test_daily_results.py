"""``results.days`` through the authenticated session gateway, real stores and a synthetic day model."""
import asyncio
from datetime import datetime, timedelta
import json
from types import SimpleNamespace
from zoneinfo import ZoneInfo

import pytest

from agent import day_summary
from gateway import daily_results
from hermes_cli import projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway import test_project_board as board_tests
from tests.gateway.test_session_assist import create, persist_turn, rpc, run

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')
assist_environment = board_tests.assist_environment
env = board_tests.env

ZONE = ZoneInfo('Pacific/Kiritimati')  # UTC+14: a UTC grouping would land on the wrong day


@pytest.fixture(autouse=True)
def desktop(env, monkeypatch):
    """The desktop's own connection, on a machine in ZONE."""
    monkeypatch.setattr(daily_results, 'get_timezone', lambda: ZONE)
    actor = env['owner'].actor
    env['authority']._native_legacy_transports = {actor.transport_id: actor}


class Model:
    """Calls anything titled ``Noise`` noise. ``down`` fails every call."""

    def __init__(self):
        self.asked, self.down = [], False

    def __call__(self, items):
        self.asked.append(items)
        if self.down:
            raise RuntimeError('model unavailable')
        judged = {item['id']: None if 'Noise' in item['title'] else f"Finished {item['title']}" for item in items}
        return f'Summary {len(self.asked)}.', judged


@pytest.fixture
def model(monkeypatch):
    fake = Model()
    monkeypatch.setattr(day_summary, 'summarize', fake)
    return fake


def noon(days_ago):
    today = datetime.now(ZONE).replace(hour=0, minute=30, second=0, microsecond=0)
    return (today - timedelta(days=days_ago)).timestamp()


def project(env, name):
    with projects_db.connect_closing(env['home'] / 'projects.db') as db:
        return projects_db.create_project(db, name=name)


async def chat(env, title, at, reply='It works now.', archived=False):
    """A finished chat last active at *at*."""
    sid = await create(env, f'chat-{title}')
    persist_turn(env, sid, f'Please do {title}', reply, at=at)
    sessions = daily_results.authority_persistence(env['authority']).sessions
    sessions.set_title(sid, title)
    if archived:
        sessions.set_archived(sid, True)
    return sid


def card(env, pid, sid, at, status='done', pr=None, dismissed=False):
    with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
        db.execute('INSERT INTO project_cards(project_id,id,owner,session_id,body,title,status,created_at,moved_at,'
                   'dismissed_at,pr) VALUES(?,?,?,?,?,?,?,?,?,?,?)',
                   (pid, sid, env['owner'].actor.subject, sid, 'body', 'Card title', status, int(at), int(at),
                    int(at) if dismissed else None, json.dumps({'number': pr}) if pr else None))


async def settled(env, **params):
    """Read, let the background summaries finish, and read again."""
    await rpc(env, 'results.days', **params)
    while tasks := list(env['authority'].__dict__.get('_daily_results_tasks', {}).values()):
        await asyncio.gather(*tasks)
        await asyncio.sleep(0)
    return await rpc(env, 'results.days', **params)


def shape(page):
    return {day['label']: {p['name']: [r['title'] for r in p['results']] for p in day['projects']} for day in page['days']}


def test_results_group_by_local_day_and_project_with_archived_and_dismissed_work(env, model):
    async def go():
        alpha, beta = project(env, 'Alpha'), project(env, 'Beta')
        early, late = noon(1), noon(1) + 3600
        card(env, alpha, await chat(env, 'Dismissed fix', early, archived=True), early, pr=7, dismissed=True)
        card(env, beta, await chat(env, 'Beta report', late), late)
        card(env, beta, await chat(env, 'Still waiting', late), late, status='needs_you')
        await chat(env, 'Trip plan', noon(0), archived=True)
        await chat(env, 'Noise fan', noon(0))
        await chat(env, 'Unanswered', noon(0), reply='')
        first = await rpc(env, 'results.days')
        # The read never waits: done cards show at once, unjudged chats and summaries do not.
        assert shape(first) == {'Today': {}, 'Yesterday': {'Beta': ['Beta report'], 'Alpha': ['Dismissed fix']}}
        assert all(day['pending'] and day['summary'] == '' for day in first['days'])
        page = await settled(env)
        assert shape(page) == {'Today': {'Other': ['Trip plan']},
                               'Yesterday': {'Beta': ['Beta report'], 'Alpha': ['Dismissed fix']}}
        assert not any(day['pending'] for day in page['days']) and page['next'] is None
        fix, = page['days'][1]['projects'][1]['results']
        assert (fix['pr'], fix['outcome']) == (7, 'Finished Dismissed fix')
        assert page['days'][1]['summary'].startswith('Summary')
        # The model sees neither unfinished nor unanswered chats, and no session ids.
        sent = [item for items in model.asked for item in items]
        assert {item['title'] for item in sent} == {'Trip plan', 'Noise fan', 'Beta report', 'Dismissed fix'}
        assert all(item['id'].startswith('r') for item in sent)
    run(go(), env)


def test_a_written_day_is_reused_until_it_changes_and_today_is_debounced(env, model, monkeypatch):
    async def go():
        pid = project(env, 'Alpha')
        card(env, pid, await chat(env, 'One', noon(1)), noon(1))
        card(env, pid, await chat(env, 'Two', noon(0)), noon(0))
        await settled(env)
        await settled(env)
        assert len(model.asked) == 2, 'an unchanged day is not written again'
        card(env, pid, await chat(env, 'Three', noon(1) + 60), noon(1) + 60)
        card(env, pid, await chat(env, 'Four', noon(0) + 1), noon(0) + 1)
        today, yesterday = (await settled(env))['days']
        assert len(model.asked) == 3, 'only the past day was written again'
        assert [r['title'] for r in today['projects'][0]['results']] == ['Four', 'Two'], 'a new result shows at once'
        assert today['summary'] and not today['pending']
        assert yesterday['summary'] == 'Summary 3.'
        monkeypatch.setattr(daily_results, '_TODAY_SECONDS', 0)
        await settled(env)
        assert len(model.asked) == 4
    run(go(), env)


def test_without_the_model_done_work_shows_and_unjudged_chats_do_not(env, model):
    model.down = True

    async def go():
        card(env, project(env, 'Alpha'), await chat(env, 'Fix', noon(1), reply='Fixed the login loop. More.'), noon(1))
        await chat(env, 'Trip plan', noon(1))
        day, = (await settled(env))['days']
        assert day['summary'] == '' and not day['pending'], 'a failed day is not asked again on every read'
        assert [(p['name'], [r['outcome'] for r in p['results']]) for p in day['projects']] == \
            [('Alpha', ['Fixed the login loop'])]
        assert len(model.asked) == 1
    run(go(), env)


def test_older_days_page_and_bad_cursors_are_refused(env, model, monkeypatch):
    monkeypatch.setattr(daily_results, '_PAGE_DAYS', 2)

    async def go():
        pid = project(env, 'Alpha')
        for ago in range(5):
            sid = await chat(env, f'Day {ago}', noon(ago))
            if ago % 2:
                card(env, pid, sid, noon(ago))
        seen, before = [], {}
        while True:
            page = await settled(env, **before)
            seen.append([r['title'] for d in page['days'] for p in d['projects'] for r in p['results']])
            if page['next'] is None:
                break
            before = {'before': page['next']}
        assert seen == [['Day 0', 'Day 1'], ['Day 2', 'Day 3'], ['Day 4']]
        refused = await env['owner'].dispatch({'id': 2, 'method': 'results.days', 'params': {'before': 'soon'}})
        assert refused['error']['data']['reason'] == 'invalid_params'
    run(go(), env)


def test_the_model_reply_cannot_add_results(monkeypatch):
    def answer(reply):
        message = SimpleNamespace(content=f'```json\n{json.dumps(reply)}\n```')
        monkeypatch.setattr(day_summary, 'call_llm', lambda **kwargs: SimpleNamespace(
            choices=[SimpleNamespace(message=message)]))
        return day_summary.summarize([{'id': 'r1', 'title': 'Fix'}, {'id': 'r2', 'title': 'Fan'}])

    assert answer({'summary': 'Fixed  the login.', 'results': [
        {'id': 'r1', 'noise': False, 'outcome': 'Login\nworks'}, {'id': 'r2', 'noise': True, 'outcome': 'x'},
        {'id': 'r9', 'noise': False, 'outcome': 'Invented'}]}) == ('Fixed the login.', {'r1': 'Login works', 'r2': None})
    for bad in ([], {'summary': 'Did things.', 'results': []},
                {'summary': '', 'results': [{'id': 'r1', 'noise': False, 'outcome': 'Done'}]}):
        with pytest.raises(ValueError):
            answer(bad)
