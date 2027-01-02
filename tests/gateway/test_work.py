"""One item for each thing the person asked for: how far along it is, and when it leaves their list."""
import asyncio
import json
import sqlite3
import time

import pytest

from agent.auto_route import named_id
from gateway import (asks, session_home_attention as attention, session_home_dispatch as home,
                     session_project_manager_supervisor as supervisor, work)
from gateway.session_contract import Submission
from gateway.session_features import FEATURES
from gateway.session_project_manager import managers
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway.test_home_attention import PR, _card, _chat, _owner
from tests.gateway.test_home_dispatch import _tool, rpc
from tests.gateway.test_project_manager import project_gateway, resolve, tool_call
from tests.gateway.test_shared_home import _resume, synthetic_owner
from tests.gateway.test_agent_message import finish, tool, use_owner
from tests.gateway.test_agent_thread_routing import OPUS
from tests.gateway.thread_routing_fixtures import seed_thread_subscription
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


async def feed(env):
    result = await rpc(env.viewer, 'home.attention', work=True)
    return result['headline'], {item['title']: item for item in result['work']}


def change(tmp_path, cid, **values):
    with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
        row = db.execute('SELECT * FROM project_cards WHERE id=?', (cid,)).fetchone()
        project_board.update(db, row, **values)


def test_finished_work_from_before_reviews_is_not_a_pile_to_review(tmp_path):
    path = tmp_path / 'projects.db'
    with projects_db.connect_closing(path) as db:
        pid = projects_db.create_project(db, name='Sample')
        with write_txn(db):
            for cid, status in (('old', 'done'), ('live', 'running')):
                db.execute("INSERT INTO project_cards(project_id,id,owner,title,body,status,moved_at) VALUES(?,?,'me','t','b',?,7)",
                           (pid, cid, status))
    raw = sqlite3.connect(path)
    raw.execute('ALTER TABLE project_cards DROP COLUMN reviewed_at')
    raw.commit()
    raw.close()
    projects_db._INITIALIZED_PATHS.discard(str(path.resolve()))
    with projects_db.connect_closing(path) as db:
        assert dict(db.execute('SELECT id,reviewed_at FROM project_cards')) == {'old': 7, 'live': None}


@pytest.mark.asyncio
async def test_parts_of_one_goal_are_one_item_that_waits_to_be_reviewed(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        one, two, chat = (_chat(env, key, project_id=env.pid) for key in ('one', 'two', 'chat'))
        now = project_board.now()
        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            _card(db, env, env.pid, 'thread-1', 'done', session=one, at=now - 90, detail='Merged.', title='List speed')
            _card(db, env, env.pid, 'thread-2', 'running', session=two, at=now - 60, title='Row icons')
            _card(db, env, env.pid, chat, 'done', session=chat, at=now - 40, title='My own chat')
            _card(db, env, env.pid, 'thread-3', 'pr_open', at=now - 30, title='Dark theme', pr=PR)
            db.execute("UPDATE project_cards SET goal='Faster sidebar',result=? WHERE id IN ('thread-1','thread-2')",
                       (work.result('The list opens at once.', 'better', 'Open the app.'),))
        env.authority.executing[two] = 1
        assert 'work' in FEATURES
        said, items = await feed(env)
        assert said == '1 in progress · 1 ready to review'
        assert {title: item['state'] for title, item in items.items()} == {
            'Faster sidebar': 'running', 'Dark theme': 'review', 'My own chat': 'done'}
        assert [part['state'] for part in items['Faster sidebar']['parts']] == ['review', 'running']

        del env.authority.executing[two]
        change(tmp_path, 'thread-2', status='done')
        item = (await feed(env))[1]['Faster sidebar']
        assert (item['state'], item['line'], item['kind'], item['how']) == (
            'review', 'The list opens at once.', 'better', 'Open the app.')

        # Seen: done on every client. An open pull request is not seen away: it is merged.
        ids = [item['id'], (await feed(env))[1]['Dark theme']['id']]
        assert await rpc(env.viewer, 'home.attention.review', ids=ids) == {'reviewed': 1}
        assert await rpc(env.viewer, 'home.attention.review', ids=ids) == {'reviewed': 0}
        said, items = await feed(env)
        assert (items['Faster sidebar']['state'], items['Dark theme']['state'], said) == ('done', 'review', '1 ready to review')

        # More work on a part is a new result to look at.
        change(tmp_path, 'thread-2', status='running')
        change(tmp_path, 'thread-2', status='done')
        assert (await feed(env))[1]['Faster sidebar']['state'] == 'review'
        assert 'work' not in await rpc(env.viewer, 'home.attention'), 'an older client gets what it always got'


@pytest.mark.asyncio
async def test_unseen_work_stays_however_old_and_abandoned_work_is_not_in_progress(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        old = project_board.now() - 9 * 24 * 3600
        with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
            _card(db, env, env.pid, 'thread-1', 'done', at=old, title='Unseen')
            _card(db, env, env.pid, 'thread-2', 'pr_open', at=old, title='Left behind',
                  pr=dict(PR, mergeable=False, detail='open, blocked, checks: failure'))
        said, items = await feed(env)
        assert said == '2 ready to review'
        assert items['Left behind']['line'] == 'PR #41 · checks failing · nobody is working on it'
        assert not any(group['count'] for group in (await rpc(env.viewer, 'home.attention'))['groups']
                       if group['key'] == 'running')


@pytest.mark.asyncio
async def test_a_handoff_is_one_item_from_the_moment_it_is_asked(tmp_path, monkeypatch):
    """The person's words, model and effort survive the manager, and the manager is never the work."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        monkeypatch.setattr(home, '_start_supervisor', lambda authority: None)
        manager = (await resolve(env))['session_id']
        oracle = (await _resume(env.viewer))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=oracle, include_inventory=False)
        seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        seen = {}
        monkeypatch.setattr(type(env.authority), '_schedule', env.schedule)

        async def model(event):
            if event.source.chat_id == oracle:
                seen['sent'] = await asyncio.to_thread(_tool, env.authority, env.runner, event, {
                    'project': env.pid, 'text': 'Make it fast.', 'title': 'Faster sidebar', 'model': 'Opus 5.6',
                    'effort': 'max'}, name='home_project')
            elif event.source.chat_id == manager:
                seen['planning'] = (await feed(env))[1]
                for title in ('List speed', 'Row icons'):
                    seen[title] = await asyncio.to_thread(tool_call, env, event, 'project_thread', {'title': title, 'brief': title})
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=oracle, input_id='go', text='the sidebar is slow, fix it')
        await async_wait_until(lambda: 'Row icons' in seen, what='the threads')
        planned = seen['planning']['Faster sidebar']
        assert (planned['state'], planned['asked'], planned['parts'], planned['session_id']) == (
            'running', 'the sidebar is slow, fix it', [], manager)
        assert planned['line'].endswith('is working out the plan')
        config = json.loads(env.store.bindings.receipt(seen['Row icons']['session_id']).policy['config_json'])
        assert (config['model']['default'], config['agent']['reasoning_effort']) == (OPUS, 'max')
        items = (await feed(env))[1]
        item = items['Faster sidebar']
        assert len(item['parts']) == 2 and item['asked'] == 'the sidebar is slow, fix it'
        assert all(part['row']['kind'] == 'task' for part in item['parts'])


@pytest.mark.asyncio
async def test_a_one_part_project_job_needs_no_manager(tmp_path, monkeypatch):
    """The main agent starts the thread itself, with what its manager would have given it, and hears what it needs."""
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        use_owner(env, monkeypatch)
        monkeypatch.setattr(home, '_start_supervisor', lambda authority: None)
        with projects_db.connect_closing(tmp_path / 'projects.db') as db:
            project_board.project_notes(db, env.pid, 'Ship on Fridays.')
        oracle = (await _resume(env.viewer))['session_id']
        await rpc(env.viewer, 'session.resume', session_id=oracle, include_inventory=False)
        seed_thread_subscription(env.store.scope.profile_dir, monkeypatch)
        seen = {}

        async def model(event):
            sid = event.source.chat_id
            if sid == oracle:
                seen['sent'] = await asyncio.to_thread(_tool, env.authority, env.runner, event, {
                    'project': env.pid, 'title': 'Dark icons', 'brief': 'Make the icons dark.'})
            else:
                seen[sid] = event.text
                await async_wait_until(lambda: 'sent' in seen, what='its place on the board')
                seen['ask'] = await tool(sid, action='ask', text='Which shade should the icons be?',
                                         why='It is a matter of taste.')
            return finish()
        env.runner._handle_message = model
        await rpc(env.viewer, 'prompt.submit', session_id=oracle, input_id='go', text='the icons are too light')
        await async_wait_until(lambda: {'ask', 'sent'} <= set(seen), what='the thread')
        sid = seen['sent']['session_id']
        assert 'Ship on Fridays.' in seen[sid] and 'Make the icons dark.' in seen[sid]
        assert seen['ask'].get('with') == 'the main agent', seen['ask']
        assert not managers(env.store), 'no manager was opened for it'
        await async_wait_until(lambda: not env.store.admissions.list(session_id=sid), what='its turn')
        asks.clear(env.store, session_id=sid, reason='answered')
        await rpc(env.viewer, 'projects.board.list', project_id=env.pid)
        item = (await feed(env))[1]['Dark icons']
        part, = item['parts']
        assert (item['state'], item['asked'], item['project_id']) == ('review', 'the icons are too light', env.pid)
        assert part['row']['agent_name']
        with projects_db.connect_closing(tmp_path / 'projects.db') as db:
            cards = db.execute('SELECT * FROM project_cards').fetchall()
            # Its manager, once there is one, notes it on the board and does not tell the person a second time.
            supervisor._record(db, env.authority, env.pid, oracle, cards,
                               [project_board.card(row) | {'status': 'done'} for row in cards])
            assert [tuple(row) for row in db.execute(
                "SELECT noted,announce FROM project_manager_notices WHERE home_kind IS NULL AND facts LIKE '%finished%'")] == [(0, 0)]


def test_a_model_is_found_by_the_name_a_person_gives_it():
    offered = ['claude-opus-5-6[1m]', 'claude-opus-5-5', 'claude-sonnet-5-6', 'gpt-6-sol']
    assert [named_id(name, offered) for name in ('Opus 5.6', 'opus', 'Claude Sonnet', 'claude-opus-5-5', 'GPT 6', 'Opus 6', '')] == [
        'claude-opus-5-6[1m]', 'claude-opus-5-6[1m]', 'claude-sonnet-5-6', 'claude-opus-5-5', 'gpt-6-sol', None, None]


def test_the_merge_checks_shorthand_is_never_the_report():
    shorthand = 'merged, unknown, checks: success'
    card = {'detail': shorthand, 'pr': {'number': 41, 'detail': shorthand}}
    assert attention._done_line(card) == 'Merged PR #41'
    assert attention._done_line({**card, 'detail': 'Chats open at once.'}) == 'Chats open at once. · Merged PR #41'
