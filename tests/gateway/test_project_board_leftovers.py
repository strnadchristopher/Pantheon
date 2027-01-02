"""``desktop_project complete`` refuses to leave a thread's own worktree with unsaved or unpushed work."""
import json
import subprocess

import pytest

from hermes_cli import projects_db
from hermes_constants import get_hermes_home
from tests.gateway import test_project_board_status as status_tests
from tests.gateway.test_project_board_status import board_chat, call, run, start, stored, write
from tools import project_tools

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')
assist_environment = status_tests.assist_environment
env = status_tests.env


def git(cwd, *args):
    subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@example.test', *args], cwd=cwd, check=True,
                   capture_output=True, stdin=subprocess.DEVNULL)


@pytest.fixture
def repo(tmp_path):
    """A main folder on beta with its pushed origin."""
    git(tmp_path, 'init', '-q', '--bare', 'origin.git')
    git(tmp_path, 'init', '-q', '-b', 'beta', 'main')
    main = tmp_path / 'main'
    (main / 'a.txt').write_text('a\n')
    git(main, 'add', '.')
    git(main, 'commit', '-qm', 'base')
    git(main, 'remote', 'add', 'origin', str(tmp_path / 'origin.git'))
    git(main, 'push', '-q', 'origin', 'beta')
    return main


async def thread(env, cwd, monkeypatch, command=None):
    """A running board task whose session works in *cwd* and ran *command*; returns its complete action."""
    pid, sid = await board_chat(env, repo='')
    from gateway.session_persistence import authority_persistence
    store = authority_persistence(env['authority'])
    with projects_db.connect_closing(env['home'] / 'projects.db') as db:
        from hermes_cli import project_board
        project_board.configure(db, pid, {'base_branch': 'beta'})
    store.sessions.update_cwd(sid, str(cwd))
    start(env, sid, 'Do the work')
    if command:
        write(env, sid, call('c1', 'terminal', command=command))
    monkeypatch.setattr(project_tools, 'project_turn', lambda task_id: (env['authority'], sid))

    def complete():
        return json.loads(project_tools._complete_action({}, 'task'))
    return pid, complete


def add_tree(main, name):
    tree = main.parent / name
    git(main, 'worktree', 'add', '-q', '-b', name, str(tree), 'beta')
    return tree, f'git worktree add -b {name} {tree} beta'


@pytest.mark.parametrize('left', ['uncommitted', 'unpushed'])
def test_work_left_in_the_threads_worktree_refuses_until_parked(env, repo, monkeypatch, left):
    async def go():
        tree, command = add_tree(repo, 'feature')
        (tree / 'b.txt').write_text('b\n')
        if left == 'unpushed':
            git(tree, 'add', '.')
            git(tree, 'commit', '-qm', 'work')
        pid, complete = await thread(env, repo, monkeypatch, command)
        refused = complete()
        assert refused['success'] is False
        assert str(tree) in refused['error'] and left in refused['error'] and 'parked' in refused['error']
        assert stored(env, pid)['completed_by'] is None
        git(repo, 'config', 'branch.feature.parked', 'waiting on hardware')
        assert complete()['success'] is True
    run(go(), env)


def test_a_worktree_the_thread_runs_in_counts_as_its_own(env, repo, monkeypatch):
    async def go():
        tree, _ = add_tree(repo, 'feature')
        (tree / 'b.txt').write_text('b\n')
        _, complete = await thread(env, tree, monkeypatch)
        assert complete()['success'] is False
    run(go(), env)


@pytest.mark.parametrize('case', ['clean', 'squashed', 'someone_elses', 'main_folder', 'missing', 'git_fails'])
def test_completion_goes_through_when_nothing_of_the_threads_is_left(env, repo, monkeypatch, case):
    async def go():
        tree, command = add_tree(repo, 'feature')
        if case == 'squashed':
            (tree / 'b.txt').write_text('b\n')
            git(tree, 'add', '.')
            git(tree, 'commit', '-qm', 'work')
            git(repo, 'merge', '-q', '--squash', 'feature')
            git(repo, 'commit', '-qm', 'squashed')
            git(repo, 'push', '-q', 'origin', 'beta')
        elif case != 'clean':
            (tree / 'b.txt').write_text('b\n')
        if case == 'someone_elses':
            command = None
        if case == 'main_folder':
            (repo / 'scratch.txt').write_text('mine\n')
            command = None
        if case == 'missing':
            tree.rename(tree.with_name('gone'))
        if case == 'git_fails':
            (tree / '.git').write_text('gitdir: /nowhere\n')
        _, complete = await thread(env, repo, monkeypatch, command)
        assert complete()['success'] is True
    run(go(), env)
