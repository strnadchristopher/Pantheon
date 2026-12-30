"""Work a Project Manager handed out is Done when its agent says so, not when a turn ends."""
from gateway import project_board_sessions
from hermes_cli import project_board, projects_db
from hermes_cli.sqlite_util import write_txn
from tests.gateway import test_project_board_status as status_tests
from tests.gateway.test_project_board_status import board_chat, finish, rpc, run, start, turn

assist_environment = status_tests.assist_environment
env = status_tests.env


async def assigned(env):
    pid, sid = await board_chat(env, repo='')
    with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
        db.execute('UPDATE project_cards SET id=? WHERE project_id=?', (project_board.ASSIGNED_CARD + 'a1', pid))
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


def test_the_card_and_its_attention_row_carry_the_stored_goal(env, monkeypatch):
    monkeypatch.setattr('gateway.session_home_attention.host_owner_subject', lambda: env['owner'].actor.subject)

    async def go():
        pid, sid = await assigned(env)
        start(env, sid, 'Publish the release')
        with projects_db.connect_closing(env['home'] / 'projects.db') as db, write_txn(db):
            project_board.update(db, project_board.get(db, pid, project_board.ASSIGNED_CARD + 'a1'), goal='Release 1.1.0')
        assert (await card_of(env, pid))['goal'] == 'Release 1.1.0'
        feed = await rpc(env, 'home.attention')
        rows = [row for group in feed['groups'] for project in group['projects'] for row in project['rows']]
        assert [row['goal'] for row in rows if row['session_id'] == sid] == ['Release 1.1.0']
    run(go(), env)
