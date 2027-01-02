"""The merge sweep against throwaway repositories, run as the script itself."""

import json
import os
import subprocess
import sys
import time
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / 'scripts' / 'merge_sweep.py'
OLD = time.time() - 72 * 3600
pytestmark = pytest.mark.skipif(sys.platform == 'win32', reason='the fake gh is a shell script')


class Sandbox:
    def __init__(self, root):
        self.root, self.repo, self.home = root, root / 'repo', root / 'home'
        self.prs = root / 'prs.json'
        self.env = {**os.environ, 'HERMES_HOME': str(self.home), 'PATH': f'{root / "bin"}:{os.environ["PATH"]}',
                    'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@t', 'GIT_COMMITTER_NAME': 't',
                    'GIT_COMMITTER_EMAIL': 't@t', 'GIT_CONFIG_GLOBAL': os.devnull,
                    'GIT_AUTHOR_DATE': f'{int(OLD)} +0000', 'GIT_COMMITTER_DATE': f'{int(OLD)} +0000'}
        (root / 'bin').mkdir()
        self.home.mkdir()
        gh = root / 'bin' / 'gh'
        gh.write_text(f'#!/bin/sh\ncat "{self.prs}"\n')
        gh.chmod(0o755)
        self.prs.write_text('[]')
        self.git('init', '-q', '--bare', str(root / 'origin.git'), cwd=root)
        self.git('init', '-q', '-b', 'beta', str(self.repo), cwd=root)
        self.commit(self.repo, 'base')
        self.git('remote', 'add', 'origin', str(root / 'origin.git'))
        self.git('push', '-q', 'origin', 'beta')

    def git(self, *args, cwd=None):
        return subprocess.run(['git', *args], cwd=cwd or self.repo, env=self.env, check=True,
                              capture_output=True, text=True).stdout.strip()

    def commit(self, tree, name):
        (Path(tree) / name).write_text(name)
        self.git('add', name, cwd=tree)
        self.git('commit', '-qm', name, cwd=tree)

    def branch(self, name, push=True):
        """A worktree on its own branch with one commit, last touched three days ago."""
        tree = self.root / name
        self.git('worktree', 'add', '-q', '-b', name, str(tree), 'beta')
        self.commit(tree, name)
        if push:
            self.git('push', '-q', 'origin', name)
        self.age(tree)
        return tree

    def age(self, tree):
        admin = Path(self.git('rev-parse', '--absolute-git-dir', cwd=tree))
        for path in (admin / 'index', admin / 'logs' / 'HEAD', *Path(tree).iterdir()):
            if path.exists():
                os.utime(path, (OLD, OLD))

    def squash_merge(self, name):
        self.git('merge', '-q', '--squash', name)
        self.git('commit', '-qm', f'squash {name}')
        self.git('push', '-q', 'origin', 'beta')

    def sweep(self, *args):
        done = subprocess.run([sys.executable, str(SCRIPT), '--repo', str(self.repo), '--gh-repo', '', *args],
                              env=self.env, capture_output=True, text=True, timeout=60, check=False)
        assert done.returncode == 0, done.stderr
        return done.stdout


@pytest.fixture
def box(tmp_path):
    return Sandbox(tmp_path)


def section(report, title):
    body = report.split(f'{title}: ', 1)
    if len(body) == 1:
        return ''
    lines = body[1].splitlines()[1:]
    return '\n'.join(line for line in lines[:next((i for i, x in enumerate(lines) if not x.startswith('- ')), len(lines))])


def test_nothing_to_report_wakes_nobody(box):
    assert box.sweep() == 'Nothing to report.\n'
    assert json.loads(box.sweep('--gate')) == {'wakeAgent': False}


def test_squash_merge_is_clearable_and_unmerged_branch_is_not(box):
    box.branch('squashed')
    box.squash_merge('squashed')
    # Beta moves on over the same file, so only PR history still knows this one landed.
    tree = box.branch('rewritten')
    box.squash_merge('rewritten')
    (box.repo / 'rewritten').write_text('changed later')
    box.git('commit', '-qam', 'later')
    box.git('push', '-q', 'origin', 'beta')
    box.prs.write_text(json.dumps([{'number': 1, 'state': 'MERGED', 'headRefName': 'rewritten', 'baseRefName': 'beta',
                                    'headRefOid': box.git('rev-parse', 'HEAD', cwd=tree), 'title': 't',
                                    'updatedAt': '2020-01-01T00:00:00Z', 'isCrossRepository': False}]))
    box.branch('forgotten')
    report = box.sweep()
    clear = section(report, 'Worktrees already in beta, safe to clear')
    assert '[squashed]' in clear and '[rewritten]' in clear and 'forgotten' not in clear
    assert section(report, 'Work not in beta, no PR') == '- forgotten'


def test_dirty_and_unpushed_worktrees(box):
    dirty = box.branch('dirty')
    (dirty / 'scratch').write_text('x')
    box.age(dirty)
    box.branch('local-only', push=False)
    rows = section(box.sweep(), 'Worktrees with unsaved or unpushed work')
    assert '[dirty]: 1 uncommitted' in rows and '[local-only]: 1 unpushed' in rows


def test_work_in_use_is_left_alone(box):
    fresh = box.branch('fresh', push=False)
    (fresh / 'just-now').write_text('x')
    held = box.branch('held', push=False)
    process = subprocess.Popen(['sleep', '60'], cwd=held)
    try:
        assert box.sweep() == 'Nothing to report.\n'
    finally:
        process.kill()
        process.wait()


def test_parked_work_is_left_out(box):
    box.branch('later', push=False)
    box.git('config', 'branch.later.parked', 'waiting on a product call')
    locked = box.branch('kept')
    box.git('worktree', 'lock', '--reason', 'parked: demo build', str(locked))
    assert box.sweep() == 'Nothing to report.\n'


def test_a_dead_session_lock_hides_nothing(box):
    tree = box.branch('crashed', push=False)
    box.git('worktree', 'lock', '--reason', 'hermes pid=999999999', str(tree))
    assert '[crashed]: 1 unpushed' in box.sweep()


def test_gate_reports_once_then_only_news(box):
    box.branch('forgotten')
    first = box.sweep('--gate')
    assert 'Work not in beta, no PR: 1' in first and '- forgotten' in first
    assert json.loads(box.sweep('--gate')) == {'wakeAgent': False}
    box.branch('another')
    assert 'another' in box.sweep('--gate')
