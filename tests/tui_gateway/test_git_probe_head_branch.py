"""``git_probe.branch`` reads a checked-out branch from ``HEAD`` without spawning ``git``, and answers exactly what
``git`` does: on a branch, in a linked worktree and a subdirectory, and (through ``git`` itself) on a detached
HEAD and outside any repository."""
import shutil
import subprocess

import pytest

from tui_gateway import git_probe

pytestmark = pytest.mark.skipif(shutil.which('git') is None, reason='needs git')


def _git(cwd, *args):
    return subprocess.run(['git', '-C', str(cwd), *args], check=True, capture_output=True, text=True).stdout.strip()


def _repo(path):
    path.mkdir()
    _git(path, 'init', '-q', '-b', 'feature/x')
    _git(path, '-c', 'user.name=t', '-c', 'user.email=t@e', 'commit', '-q', '--allow-empty', '-m', 'one')
    return path


def _expected(cwd):
    return git_probe.run_git(str(cwd), 'branch', '--show-current') or git_probe.run_git(str(cwd), 'rev-parse', '--short', 'HEAD')


def test_branch_matches_git_without_spawning_it_on_a_branch(tmp_path, monkeypatch):
    repo = _repo(tmp_path / 'repo')
    (repo / 'sub' / 'dir').mkdir(parents=True)
    worktree = tmp_path / 'wt'
    _git(repo, 'worktree', 'add', '-q', '-b', 'other', str(worktree))
    expected = {cwd: _expected(cwd) for cwd in (repo, repo / 'sub' / 'dir', worktree)}
    monkeypatch.setattr(git_probe, 'run_git', lambda *a: pytest.fail('spawned git for a branch HEAD'))
    assert {cwd: git_probe.branch(str(cwd)) for cwd in expected} == expected
    assert expected[repo] == 'feature/x' and expected[worktree] == 'other'


def test_detached_head_and_no_repository_ask_git(tmp_path):
    repo = _repo(tmp_path / 'repo')
    _git(repo, 'checkout', '-q', '--detach')
    plain = tmp_path / 'plain'
    plain.mkdir()
    assert git_probe._head_branch(str(repo)) is None
    assert git_probe.branch(str(repo)) == _git(repo, 'rev-parse', '--short', 'HEAD')
    assert git_probe._head_branch(str(plain)) is None or (tmp_path / '.git').exists()


def test_git_environment_overrides_ask_git(tmp_path, monkeypatch):
    repo = _repo(tmp_path / 'repo')
    monkeypatch.setenv('GIT_DIR', str(repo / '.git'))
    assert git_probe._head_branch(str(repo)) is None
