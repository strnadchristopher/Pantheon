"""A project's decision ledger through the authenticated session gateway and a disposable profile store."""
import pytest

from hermes_cli import project_decisions, projects_db
from tests.gateway import test_session_assist
from tests.gateway.test_session_assist import rpc, run

env = test_session_assist.env

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')


async def refused(env, method, **params):
    response = await env['owner'].dispatch({'id': 2, 'method': method, 'params': params})
    return response['error']['data']['reason']


def projects(env, *names):
    with projects_db.connect_closing(env['home'] / 'projects.db') as db:
        return [projects_db.create_project(db, name=name) for name in names]


def test_decisions_are_recorded_corrected_dismissed_and_restored_at_their_revision(env):
    async def go():
        [pid] = projects(env, 'Synthetic project')
        saved = (await rpc(env, 'projects.decisions.save', project_id=pid, id='d1',
                           decision='  Keep the board read-only on narrow panels ',
                           rationale='Drag targets are too small below 600px.'))['decision']
        assert saved['decision'] == 'Keep the board read-only on narrow panels'
        assert saved['revision'] == 1 and saved['dismissed_at'] is None
        assert await rpc(env, 'projects.decisions.list', project_id=pid) == {'decisions': [saved]}
        # The same id cannot be recorded twice; a correction names the revision it read.
        assert await refused(env, 'projects.decisions.save', project_id=pid, id='d1', decision='Again') \
            == 'revision_conflict'
        corrected = (await rpc(env, 'projects.decisions.save', project_id=pid, id='d1', revision=1,
                               decision='Keep the board read-only below 600px', rationale=''))['decision']
        assert corrected['revision'] == 2 and corrected['rationale'] == ''
        assert await refused(env, 'projects.decisions.save', project_id=pid, id='d1', revision=1,
                             decision='Stale overwrite') == 'revision_conflict'
        dismissed = (await rpc(env, 'projects.decisions.act', project_id=pid, id='d1', revision=2,
                               action='dismiss'))['decision']
        assert dismissed['dismissed_at'] is not None and dismissed['revision'] == 3
        # A retried dismissal (a reply lost to a dropped connection) is not a second change.
        again = (await rpc(env, 'projects.decisions.act', project_id=pid, id='d1', revision=3,
                           action='dismiss'))['decision']
        assert again == dismissed
        assert (await rpc(env, 'projects.decisions.list', project_id=pid))['decisions'] == []
        listed = await rpc(env, 'projects.decisions.list', project_id=pid, include_dismissed=True)
        assert listed == {'decisions': [dismissed]}
        assert await refused(env, 'projects.decisions.save', project_id=pid, id='d1', revision=3,
                             decision='Edit while dismissed') == 'invalid_params'
        restored = (await rpc(env, 'projects.decisions.act', project_id=pid, id='d1', revision=3,
                              action='restore'))['decision']
        assert restored['dismissed_at'] is None and restored['decision'] == corrected['decision']
    run(go(), env)


def test_decisions_belong_to_one_project_and_refuse_bad_input(env):
    async def go():
        first, second = projects(env, 'First synthetic', 'Second synthetic')
        await rpc(env, 'projects.decisions.save', project_id=first, id='d1', decision='Use SQLite for the cache')
        assert (await rpc(env, 'projects.decisions.list', project_id=second))['decisions'] == []
        assert await refused(env, 'projects.decisions.act', project_id=second, id='d1', revision=1,
                             action='dismiss') == 'not_found'
        assert await refused(env, 'projects.decisions.list', project_id='missing') == 'not_found'
        assert await refused(env, 'projects.decisions.save', project_id=first, id='d2', decision='   ') \
            == 'invalid_params'
        assert await refused(env, 'projects.decisions.save', project_id=first, id='d2',
                             decision='x' * (project_decisions.DECISION_LIMIT + 1)) == 'invalid_params'
        assert await refused(env, 'projects.decisions.act', project_id=first, id='d1', revision=1,
                             action='delete') == 'invalid_params'
        assert await refused(env, 'projects.decisions.list', project_id='  ') == 'invalid_params'
    run(go(), env)


def test_decisions_survive_the_owner_closing_and_leave_with_their_project(env):
    async def go():
        [pid] = projects(env, 'Synthetic project')
        await rpc(env, 'projects.decisions.save', project_id=pid, id='d1', decision='Ship behind a flag',
                  rationale='The migration is one-way.')
    run(go(), env)  # closes the owner
    with projects_db.connect_closing(env['home'] / 'projects.db') as db:
        [row] = db.execute('SELECT decision, rationale FROM project_decisions WHERE project_id=?', (pid := db.execute(
            'SELECT id FROM projects').fetchone()[0],)).fetchall()
        assert tuple(row) == ('Ship behind a flag', 'The migration is one-way.')
        db.execute('DELETE FROM projects WHERE id=?', (pid,))
        db.commit()
        assert db.execute('SELECT COUNT(*) FROM project_decisions').fetchone()[0] == 0


def test_runtime_describe_advertises_the_ledger(env):
    async def go():
        described = await rpc(env, 'runtime.describe')
        assert 'project-decisions-v1' in described['capabilities']
    run(go(), env)