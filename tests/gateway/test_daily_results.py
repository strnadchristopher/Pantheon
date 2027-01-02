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
import hermes_time
import hermes_yaml as yaml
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


def configure(env, monkeypatch, since):
    """The profile's own config.yaml, read by the real loaders, in Central time."""
    monkeypatch.setattr(daily_results, 'get_timezone', hermes_time.get_timezone)
    monkeypatch.delenv('HERMES_TIMEZONE', raising=False)
    path = env['home'] / 'config.yaml'
    config = (yaml.safe_load(path.read_text()) or {}) if path.exists() else {}
    config.pop('results', None)
    path.write_text(yaml.safe_dump({**config, 'timezone': 'America/Chicago'})
                    + f'\nresults:\n  summaries_since: {since}\n')
    hermes_time.reset_cache()


def central(day, hour, minute):
    return datetime(2026, 12, day, hour, minute, tzinfo=ZoneInfo('America/Chicago')).timestamp()


@pytest.mark.parametrize('since', ['"2026-12-20"', '2026-12-20'])
def test_days_before_the_start_date_list_their_chats_without_a_model_call(env, model, monkeypatch, since):
    async def go():
        configure(env, monkeypatch, '""')
        await chat(env, 'Written before', central(18, 12, 0))
        await chat(env, 'Noise fan', central(18, 12, 5))
        await settled(env)
        assert len(model.asked) == 1, 'without a start date every day is written'

        configure(env, monkeypatch, since)
        await chat(env, 'New on a written day', central(18, 13, 0))
        await chat(env, 'Late on the 19th', central(19, 23, 30))  # already the 20th in UTC
        await chat(env, 'Early on the 20th', central(20, 0, 30))
        page = await settled(env)
        assert [[item['title'] for item in items] for items in model.asked[1:]] == [['Early on the 20th']]
        days = {day['day']: day for day in page['days']}
        assert not any(day['pending'] for day in page['days'])
        assert days['2026-12-20']['summary'] == 'Summary 2.'
        assert days['2026-12-19']['summary'] == ''
        assert days['2026-12-18']['summary'] == 'Summary 1.', 'a summary already written stays'
        titles = {key: [r['title'] for p in day['projects'] for r in p['results']] for key, day in days.items()}
        assert titles == {'2026-12-20': ['Early on the 20th'], '2026-12-19': ['Late on the 19th'],
                          '2026-12-18': ['New on a written day', 'Written before']}
    run(go(), env)


def test_an_unreadable_start_date_writes_nothing(env, model, monkeypatch):
    async def go():
        configure(env, monkeypatch, 'Dec 20')
        await chat(env, 'Trip plan', central(21, 12, 0))
        day, = (await settled(env))['days']
        assert model.asked == [] and day['projects'][0]['results'][0]['title'] == 'Trip plan'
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


def test_a_day_is_what_was_asked_what_shipped_and_what_is_still_open(env, model):
    async def go():
        pid = project(env, 'Alpha')
        one, two, late = [await chat(env, title, noon(0)) for title in ('List', 'Icons', 'Export')]
        for sid, status in ((one, 'done'), (two, 'done'), (late, 'running')):
            card(env, pid, sid, noon(0), status=status)
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            db.execute("UPDATE project_cards SET goal=?,request=?,result=?,id='c-'||id WHERE session_id IN (?,?)", (
                'Faster sidebar', 'home-project:a', json.dumps({'kind': 'better', 'summary': 'It opens at once.',
                                                                'how': 'Open it.'}), one, two))
            db.execute('INSERT INTO work_items(id,owner,project_id,title,asked,session_id,created_at) VALUES(?,?,?,?,?,?,?)',
                       ('home-project:a', env['owner'].actor.subject, pid, 'Faster sidebar', 'the sidebar is slow', 'pm',
                        int(noon(0))))
        day, = (await settled(env, work=True))['days']
        ask, = day['projects'][0]['asks']
        assert (ask['title'], ask['asked'], ask['kind'], ask['line'], ask['how'], ask['state']) == (
            'Faster sidebar', 'the sidebar is slow', 'better', 'It opens at once.', 'Open it.', 'review')
        assert len(ask['results']) == 2 and day['projects'][0]['results'] == []
        assert [item['session_id'] for item in day['open']] == [late]
        assert (day['asked'], day['shipped']) == (2, 1)
        assert 'open' not in (await settled(env))['days'][0]
    run(go(), env)
