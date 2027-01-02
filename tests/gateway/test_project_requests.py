"""Which threads make up one request, read from a real projects database."""
from gateway import project_requests
from hermes_cli import projects_db
from hermes_cli.sqlite_util import write_txn


def add(db, pid, cid, status, request='turn-1', dismissed=None):
    with write_txn(db):
        db.execute("""INSERT INTO project_cards(project_id,id,owner,title,body,status,created_at,request,dismissed_at)
                      VALUES(?,?,'me',?,'',?,1,?,?)""", (pid, cid, cid, status, request, dismissed))


def test_a_request_waits_only_for_its_own_live_threads(tmp_path):
    with projects_db.connect_closing(tmp_path / 'projects.db') as db:
        pid = projects_db.create_project(db, name='Sample')
        add(db, pid, 'a', 'done')
        add(db, pid, 'later', 'todo')
        add(db, pid, 'other', 'running', request='turn-2')
        add(db, pid, 'dropped', 'running', dismissed=1)
        assert not project_requests.others_working(db, pid, 'a')
        add(db, pid, 'b', 'running')
        assert project_requests.others_working(db, pid, 'a') and not project_requests.others_working(db, pid, 'b')


def test_a_follow_up_joins_an_open_request_and_starts_a_new_one_after_it(tmp_path):
    with projects_db.connect_closing(tmp_path / 'projects.db') as db:
        pid = projects_db.create_project(db, name='Sample')
        add(db, pid, 'a', 'done')
        add(db, pid, 'b', 'running')
        row = db.execute("SELECT * FROM project_cards WHERE id='a'").fetchone()
        assert project_requests.for_send(db, row, 'turn-9') == 'turn-1'
        with write_txn(db):
            db.execute("UPDATE project_cards SET status='done' WHERE id='b'")
        assert project_requests.for_send(db, row, 'turn-9') == 'turn-9'


def test_threads_with_one_goal_are_told_together_whoever_started_them():
    rows = [{'id': 'a', 'request': 'turn-1', 'goal': 'Faster sidebar'}, {'id': 'b', 'request': 'turn-9', 'goal': 'Faster sidebar'},
            {'id': 'c', 'request': 'turn-1', 'goal': None}, {'id': 'd', 'request': None, 'goal': None}]
    assert [project_requests.key(row) for row in rows] == ['goal:Faster sidebar', 'goal:Faster sidebar', 'turn-1', 'card:d']
