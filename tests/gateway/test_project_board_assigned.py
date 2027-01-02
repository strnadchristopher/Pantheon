"""Work a Project Manager handed out is Done when its agent says so, not when a turn ends."""
import time

import pytest

from gateway import ask_flow, asks, project_board_sessions
from gateway import session_project_manager_supervisor as supervisor
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway import test_project_board_status as status_tests
from tests.gateway.test_project_board_status import board_chat, finish, rpc, run, start, turn
from tests.gateway.test_project_manager import board_thread, project_gateway, resolve
from tests.gateway.test_shared_home import synthetic_owner

assist_environment = status_tests.assist_environment
env = status_tests.env
CARD = 'thread-a1'  # the id a manager's thread gets


async def assigned(env):
    pid, sid = await board_chat(env, repo='')
    with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
        db.execute('UPDATE project_cards SET id=? WHERE project_id=?', (CARD, pid))
    return pid, sid


async def card_of(env, pid):
    card, = (await rpc(env, 'projects.board.list', project_id=pid))['cards']
    return card


def test_a_progress_report_leaves_assigned_work_in_progress(env):
    async def go():
        pid, sid = await assigned(env)
        turn(env, sid, 'Publish the release', 'The promotion checks are running on another host.')
        assert (await card_of(env, pid))['status'] == 'running'
        claimed = start(env, sid, 'Carry on')
        project_board_sessions.complete_from_agent(env['authority'], sid)
        finish(env, claimed, 'Published and verified.')
        card = await card_of(env, pid)
        assert (card['status'], card['detail']) == ('done', 'Published and verified.')
    run(go(), env)


def test_a_result_nobody_called_complete_stops_being_in_progress(env, monkeypatch):
    """Neither its agent nor its manager said more: the person sees what it ended on instead of a card stuck for days."""
    async def go():
        pid, sid = await assigned(env)
        turn(env, sid, 'Publish the release', 'Everything is published.')
        assert (await card_of(env, pid))['status'] == 'running'
        monkeypatch.setattr(asks, 'HOLD', 0)
        card = await card_of(env, pid)
        assert (card['status'], card['detail']) == ('done', 'Everything is published.')
    run(go(), env)


def test_the_card_and_its_attention_row_carry_the_stored_goal(env, monkeypatch):
    monkeypatch.setattr('gateway.session_home_attention.host_owner_subject', lambda: env['owner'].actor.subject)

    async def go():
        pid, sid = await assigned(env)
        start(env, sid, 'Publish the release')
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, CARD), goal='Release 1.1.0')
        assert (await card_of(env, pid))['goal'] == 'Release 1.1.0'
        feed = await rpc(env, 'home.attention')
        rows = [row for group in feed['groups'] for project in group['projects'] for row in project['rows']]
        assert [row['goal'] for row in rows if row['session_id'] == sid] == ['Release 1.1.0']
    run(go(), env)


def test_renaming_a_goal_keeps_its_cards_together(env):
    async def go():
        pid, _sid = await assigned(env)
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            for name, goal in (('Notes', 'Release 1.1.0'), ('Other', 'iPhone app')):
                project_board.save(db, env['owner'].actor, pid, name.lower(), None, name, name=name, goal=goal)
            card = project_board.get(db, pid, CARD)
            with write_txn(db):
                card = project_board.update(db, card, goal='Release 1.1.0')
            project_board.rename_goal(db, card, 'Release 1.2.0')
            goals = {key: project_board.get(db, pid, key)['goal'] for key in (CARD, 'notes', 'other')}
            assert goals == {CARD: 'Release 1.2.0', 'notes': 'Release 1.2.0', 'other': 'iPhone app'}
    run(go(), env)


def test_idle_assigned_work_can_be_marked_done_for_its_agent(env):
    async def go():
        pid, sid = await assigned(env)
        claimed = start(env, sid, 'Publish the release')
        act = dict(project_id=pid, id=CARD, action='complete')
        busy = await env['owner'].dispatch(dict(id=2, method='projects.board.act', params={
            **act, 'revision': (await card_of(env, pid))['revision']}))
        assert busy['error']['data']['reason'] == 'session_busy'
        finish(env, claimed, 'Everything is published.')
        card = await card_of(env, pid)
        assert card['status'] == 'running'
        await rpc(env, 'projects.board.act', **act, revision=card['revision'])
        for _ in range(2):
            assert (await card_of(env, pid))['status'] == 'done'
        assert asks.listed(env['authority'].persistence) == []
    run(go(), env)


@pytest.mark.asyncio
@pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')
async def test_idle_assigned_work_wakes_its_manager_once_and_nobody_else(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as gate:
        parent = (await resolve(gate))['session_id']
        sid = board_thread(gate, CARD)
        owner = {'authority': gate.authority}
        woken = []

        async def wake(*args):
            woken.append(args)
            return True

        def handed():
            return [row for row in gate.store.admissions.list(session_id=parent) if 'ask:' in row.request_id]

        for number in range(3):  # its own background work wakes it, and it reports progress again
            turn(owner, sid, f'Step {number}', f'Step {number} is running.', automation=number > 0)
            await supervisor._observe(gate.authority)
            for hours in (1, 7, 30):
                await ask_flow.drive(gate.authority, wake, now=time.time() + hours * 3600)
            gate.authority.__dict__.pop('_asks_handed', None)  # as after a restart
        [ask] = asks.listed(gate.store)
        assert (ask['level'], len(handed()), woken) == ('manager', 1, [])

        # A real question is not hidden behind it, and settling that one does not finish the work.
        turn(owner, sid, 'Step 3', 'Which signing team should I use?', automation=True)
        await supervisor._observe(gate.authority)
        [ask] = asks.listed(gate.store)
        assert ask['text'] == 'Which signing team should I use?'
        asks.clear(gate.store, ask_id=ask['id'], reason='Personal')
        turn(owner, sid, 'Personal', 'Signing now.', automation=True)
        await supervisor._observe(gate.authority)
        assert await _status(gate) == 'running' and asks.listed(gate.store) == []

        # New instructions start again, and the manager closes the card by settling.
        turn(owner, sid, 'Publish it', 'Published.')
        await supervisor._observe(gate.authority)
        [ask] = asks.listed(gate.store)
        assert await _status(gate) == 'running'
        asks.clear(gate.store, ask_id=ask['id'], reason='Checked: it is published.')
        assert await _status(gate) == 'done'


async def _status(gate):
    from tests.gateway.test_home_dispatch import rpc as call
    card, = (await call(gate.viewer, 'projects.board.list', project_id=gate.pid))['cards']
    return card['status']
