"""A placed subagent's work goes out as a commit and comes home as a branch, over real git repositories."""
import os
import subprocess
import sys

import pytest

from agent.subagents import remote_worktree as remote

pytestmark = pytest.mark.skipif(sys.platform == 'win32', reason='helpers run on Linux and macOS')


class Tree(remote.RemoteWorktree):
    """The machine is a directory of this one, so git reaches it by path instead of SSH."""

    @property
    def url(self):
        return f'{self.ssh}/{self.store}'


def git(cwd, *args):
    return subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@t', *args], cwd=cwd, check=True,
                          capture_output=True, text=True).stdout.strip()


def make_repo(tmp_path):
    root = tmp_path / 'project'
    root.mkdir()
    git(root, 'init', '-q', '-b', 'main')
    (root / 'a.txt').write_text('base\n')
    git(root, 'add', '.')
    git(root, 'commit', '-qm', 'base')
    return root


@pytest.fixture
def repo(tmp_path):
    return make_repo(tmp_path)


def machine(tmp_path, name):
    home = tmp_path / name
    home.mkdir()

    def run(script):
        done = subprocess.run(['bash', '-c', script], env={'PATH': os.environ['PATH'], 'HOME': str(home)},
                              capture_output=True, text=True, check=False)
        assert done.returncode == 0, done.stderr
        return done.stdout
    return home, run


def tree_for(repo, home):
    planned = remote.plan(str(repo), str(home), 'sa-1')
    return Tree(planned.repo_root, planned.ssh, planned.name, planned.base)


def test_commits_and_uncommitted_files_both_come_home(repo, tmp_path):
    home, run = machine(tmp_path, 'archie')
    tree = tree_for(repo, home)
    there = remote.prepare(tree, run)
    with open(f'{there}/a.txt', 'a') as f:
        f.write('committed\n')
    git(there, 'commit', '-qam', 'work')
    with open(f'{there}/new.txt', 'w') as f:
        f.write('left over\n')
    result = remote.bring_home(tree, run)
    assert result['branch'] == 'hermes-subagent/subagent-sa-1'
    assert git(repo, 'show', f"{result['branch']}:a.txt") == 'base\ncommitted'
    assert git(repo, 'show', f"{result['uncommitted']}:new.txt") == 'left over'
    assert not os.path.exists(there)
    assert git(repo, 'status', '--porcelain') == '' and git(repo, 'branch', '--show-current') == 'main'


def test_a_subagent_that_changed_nothing_leaves_no_branch(repo, tmp_path):
    home, run = machine(tmp_path, 'archie')
    tree = tree_for(repo, home)
    remote.prepare(tree, run)
    assert remote.bring_home(tree, run) == {'branch': None, 'commit': None, 'uncommitted': None}
    assert git(repo, 'branch', '--list', 'hermes-subagent/*') == ''


@pytest.mark.parametrize('dirty', [True, False])
def test_work_goes_on_from_the_snapshot_on_another_machine(repo, tmp_path, dirty):
    home, run = machine(tmp_path, 'archie')
    tree = tree_for(repo, home)
    there = remote.prepare(tree, run)
    with open(f'{there}/a.txt', 'a') as f:
        f.write('committed\n')
    git(there, 'commit', '-qam', 'work')
    if dirty:
        with open(f'{there}/new.txt', 'w') as f:
            f.write('half done\n')
    kept = remote.snapshot(tree, run)
    assert git(there, 'status', '--porcelain') == ('?? new.txt' if dirty else '')

    home, run = machine(tmp_path, 'haiku')  # the first machine is gone
    tree = tree_for(repo, home)
    there = remote.prepare(tree, run, start=kept)
    assert git(there, 'log', '-1', '--format=%s') == 'work'
    assert git(there, 'status', '--porcelain') == ('?? new.txt' if dirty else '')
    assert remote.bring_home(tree, run)['commit'] == git(repo, 'rev-parse', 'hermes-subagent/subagent-sa-1')


def test_a_repositorys_own_hooks_do_not_run_on_the_machine(repo, tmp_path):
    home, run = machine(tmp_path, 'archie')
    tree = tree_for(repo, home)
    remote.prepare(tree, run)
    remote.bring_home(tree, run)
    hook = home / tree.store / 'hooks' / 'post-checkout'
    hook.parent.mkdir(exist_ok=True)
    hook.write_text(f'#!/bin/sh\ntouch {tmp_path}/hook-ran\n')
    hook.chmod(0o755)
    remote.prepare(tree, run)
    assert not (tmp_path / 'hook-ran').exists()
