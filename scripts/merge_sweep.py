#!/usr/bin/env python3
"""List finished or forgotten work that has not reached beta. Reports only: never deletes, merges or pushes.

    scripts/merge_sweep.py              print every finding
    scripts/merge_sweep.py --gate       scheduled mode: a short digest when there is news, else wake nobody

Park something on purpose with ``git config branch.<name>.parked "<reason>"`` (a detached worktree:
``git worktree lock --reason "<reason>" <path>``). Parked work is left out of the report.
Standard library only; the one write to the repository is ``git fetch``.
"""

import argparse
import calendar
import json
import os
import re
import sqlite3
import subprocess
import time
from pathlib import Path

PR_IDLE_H = 12  # an open PR, or a branch without one, untouched this long is a straggler
WORK_IDLE_H = 6  # a worktree touched more recently, or by a thread active this recently, is in use
REMIND_H = 24  # unchanged findings are sent again this often
SHOWN = 4  # names per category in the digest; the report file holds all of them
BASES = ('beta', 'main')
TITLES = {'error': 'Could not check', 'pr': 'Open PRs gone quiet', 'branch': 'Work not in beta, no PR',
          'dirty': 'Worktrees with unsaved or unpushed work', 'clear': 'Worktrees already in beta, safe to clear'}


def run(argv, cwd, timeout=120):
    return subprocess.run(argv, cwd=cwd, capture_output=True, text=True, encoding='utf-8', errors='replace',
                          timeout=timeout, check=False)


class Repo:
    def __init__(self, path, base):
        self.path, self.base = path, base
        self.base_tree = self.out('rev-parse', f'{base}^{{tree}}')
        if not self.base_tree:
            raise SystemExit(f'merge sweep: {base} is missing in {path}')

    def git(self, *args, cwd=None):
        return run(['git', *args], cwd or self.path)

    def out(self, *args, cwd=None):
        done = self.git(*args, cwd=cwd)
        return done.stdout.strip() if done.returncode == 0 else ''

    def is_ancestor(self, a, b):
        return self.git('merge-base', '--is-ancestor', a, b).returncode == 0

    def in_base(self, tip, branch, merged):
        """Squash merges hide work from ancestry, so also ask PR history, then compare content."""
        if self.is_ancestor(tip, self.base):
            return True
        if any(tip == head or self.is_ancestor(tip, head) for head in merged.get(branch, ())):
            return True
        # Merging the branch into beta would change nothing.
        done = self.git('merge-tree', '--write-tree', self.base, tip)
        return done.returncode == 0 and done.stdout.split()[0] == self.base_tree

    def worktrees(self):
        trees = []
        for block in self.out('worktree', 'list', '--porcelain').split('\n\n'):
            fields = dict(line.partition(' ')[::2] for line in block.splitlines())
            if 'worktree' in fields and 'bare' not in fields:
                trees.append({'path': fields['worktree'], 'head': fields.get('HEAD', ''), 'locked': fields.get('locked'),
                              'branch': fields.get('branch', '').removeprefix('refs/heads/'),
                              'missing': not Path(fields['worktree']).is_dir()})
        return trees

    def parked(self):
        found = {}
        for line in self.out('config', '--get-regexp', r'^branch\..*\.parked$').splitlines():
            key, _, reason = line.partition(' ')
            if reason.strip():
                found[key[len('branch.'):-len('.parked')]] = reason.strip()
        return found

    def touched(self, tree, changed):
        """The newest sign of work in *tree*: its index, HEAD log, or a changed file."""
        admin = self.out('rev-parse', '--absolute-git-dir', cwd=tree)
        paths = [Path(admin, 'index'), Path(admin, 'logs', 'HEAD'), *(Path(tree, name) for name in changed[:200])]
        return max((p.lstat().st_mtime for p in paths if os.path.lexists(p)), default=0)


def pull_requests(repo, gh_repo):
    argv = ['gh', 'pr', 'list', '--state', 'all', '--limit', '2000',
            '--json', 'number,state,headRefName,headRefOid,baseRefName,updatedAt,title,isCrossRepository']
    done = run(argv + (['-R', gh_repo] if gh_repo else []), repo.path)
    if done.returncode:
        raise RuntimeError(done.stderr.strip().splitlines()[-1] if done.stderr.strip() else 'gh failed')
    return [pr for pr in json.loads(done.stdout) if not pr.get('isCrossRepository')]


def active_work(home, now):
    """``(text, cwds, branches)`` of threads running or active lately: what their tools were asked to do."""
    text, cwds, branches = [], set(), set()
    if not (home / 'state.db').exists():
        return '', cwds, branches
    running = set()
    if (home / 'projects.db').exists():
        db = sqlite3.connect(f'file:{home / "projects.db"}?mode=ro', uri=True, timeout=20)  # health: allow HX015 -- read-only, short-lived standalone process
        running = {row[0] for row in db.execute(
            "SELECT session_id FROM project_cards WHERE status IN ('running','triage') AND dismissed_at IS NULL")}
        db.close()
    db = sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True, timeout=20)  # health: allow HX015 -- read-only, short-lived standalone process
    since = now - WORK_IDLE_H * 3600
    for sid, cwd, branch, last in db.execute('SELECT id, cwd, git_branch, last_activity_at FROM sessions'):
        if sid not in running and float(last or 0) < since:
            continue
        cwds.add(cwd or '')
        branches.add(branch or '')
        text += [row[0] for row in db.execute(
            'SELECT tool_calls FROM messages WHERE session_id=? AND timestamp>? AND tool_calls IS NOT NULL',
            (sid, since))]
    db.close()
    return '\n'.join(text), cwds, branches


def held_by_a_process(lock):
    """A Hermes session lock counts only while its process runs; one it left behind hides nothing."""
    pid = re.search(r'pid=(\d+)', lock or '')
    return bool(lock is not None and (not pid or Path('/proc', pid[1]).exists()))


def process_cwds():
    found = set()
    for link in Path('/proc').glob('[0-9]*/cwd'):
        try:
            found.add(os.readlink(link))
        except OSError:
            pass
    return found


def read_prs(repo, gh_repo):
    """``(latest PR by branch, merged heads by branch, branches with an open PR, findings)``."""
    try:
        prs, findings = pull_requests(repo, gh_repo), []
    except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as exc:
        prs, findings = [], [('error', 'gh', f'pull requests ({exc})')]
    latest, merged, open_heads = {}, {}, set()
    for pr in sorted(prs, key=lambda pr: pr['number']):
        latest[pr['headRefName']] = pr
        if pr['state'] == 'MERGED' and pr['baseRefName'] in BASES:
            merged.setdefault(pr['headRefName'], []).append(pr['headRefOid'])
        if pr['state'] == 'OPEN':
            open_heads.add(pr['headRefName'])
    return latest, merged, open_heads, findings


class Use:
    """What says a worktree is being worked in: processes and recent threads."""

    def __init__(self, home, main, now):
        self.text, cwds, self.branches = active_work(home, now)
        self.cwds, self.main, self.now = cwds | process_cwds(), main, now

    def holds(self, tree):
        path, branch = tree['path'], tree['branch']
        if held_by_a_process(tree['locked']) or (branch and branch not in BASES and branch in self.branches):
            return True
        # The main folder's path prefixes most commands, so only its own files say whether it is in use.
        if path == self.main:
            return False
        return (any(cwd == path or cwd.startswith(path + '/') for cwd in self.cwds)
                or bool(re.search(re.escape(path) + r'(?![\w.-])', self.text)))


def check_tree(repo, tree, use, merged):
    """``(state, detail)``: busy, error, dirty, clear or nothing to say."""
    path = tree['path']
    if use.holds(tree):
        return 'busy', ''
    if tree['missing']:
        return 'clear', ': folder is gone'
    status = repo.git('--no-optional-locks', 'status', '--porcelain', '-z', '--no-renames', cwd=path)
    if status.returncode:
        return 'error', ': git status failed'
    changed = [entry[3:] for entry in status.stdout.split('\0') if entry]
    if use.now - repo.touched(path, changed) < WORK_IDLE_H * 3600:
        return 'busy', ''
    done = repo.in_base(tree['head'], tree['branch'], merged)
    unpushed = 0 if done else int(repo.out('rev-list', '--count', tree['head'], '--not', '--remotes') or 0)
    what = [f'{len(changed)} uncommitted'] if changed else []
    what += [f'{unpushed} unpushed'] if unpushed else []
    if what:
        return 'dirty', f': {", ".join(what)}'
    return ('clear', '') if done and path != use.main else ('', '')


def check_trees(repo, use, trees, parked, merged):
    """``(findings, branches already spoken for, branches in use)``."""
    findings, covered, busy = [], set(), set()
    for tree in trees:
        branch, lock = tree['branch'], tree['locked']
        if branch in parked or (lock is not None and not lock.startswith('hermes ')):
            covered.add(branch)
            continue
        state, detail = check_tree(repo, tree, use, merged)
        if state == 'busy':
            busy.add(branch)
        elif state:
            name = f'{tree["path"].replace(str(Path.home()), "~")} [{branch or "detached"}]'
            findings.append((state, tree['path'], name + detail))
        if state == 'dirty':
            covered.add(branch)
    return findings, covered, busy


def unmerged_branches(repo, skip, latest, merged, now):
    refs, findings = {}, []
    listing = repo.out('for-each-ref', '--format=%(refname) %(objectname) %(committerdate:unix)',
                       'refs/heads', 'refs/remotes/origin')
    for line in listing.splitlines():
        ref, tip, date = line.split()
        branch = re.sub(r'^refs/(heads|remotes/origin)/', '', ref)
        if branch not in (*BASES, 'HEAD'):
            refs.setdefault(branch, {})[tip] = int(date)
    for branch, tips in sorted(refs.items()):
        if branch in skip:
            continue
        left = {tip: date for tip, date in tips.items() if not repo.in_base(tip, branch, merged)}
        if not left or now - max(left.values()) < PR_IDLE_H * 3600:
            continue
        pr = latest.get(branch)
        note = f' (PR #{pr["number"]} {pr["state"].lower()})' if pr else ''
        findings.append(('branch', branch, f'{branch}{note}'))
    return findings


def quiet_prs(latest, skip, now):
    findings = []
    for pr in latest.values():
        if pr['state'] != 'OPEN' or pr['headRefName'] in skip:
            continue
        idle = (now - calendar.timegm(time.strptime(pr['updatedAt'], '%Y-%m-%dT%H:%M:%SZ'))) / 3600
        if idle >= PR_IDLE_H:
            findings.append(('pr', str(pr['number']), f'#{pr["number"]} {pr["title"]} ({idle:.0f}h)'))
    return findings


def sweep(repo, home, gh_repo, now):
    """``[(category, key, line)]``; the key identifies the finding from one run to the next."""
    latest, merged, open_heads, findings = read_prs(repo, gh_repo)
    parked, trees = set(repo.parked()), repo.worktrees()
    use = Use(home, trees[0]['path'] if trees else '', now)
    found, covered, busy = check_trees(repo, use, trees, parked, merged)
    findings += found
    findings += unmerged_branches(repo, parked | covered | busy | open_heads, latest, merged, now)
    return findings + quiet_prs(latest, parked | busy, now)


def render(findings, limit=None):
    lines = []
    for category, title in TITLES.items():
        rows = [line for kind, _, line in findings if kind == category]
        if not rows:
            continue
        lines.append(f'{title}: {len(rows)}')
        lines += [f'- {row}' for row in rows[:limit]]
        if limit and len(rows) > limit:
            lines.append(f'- and {len(rows) - limit} more')
    return '\n'.join(lines)


def gate(findings, state_dir, now):
    """Print the digest when something is new (or a day has passed), else the line that wakes nobody."""
    state_dir.mkdir(parents=True, exist_ok=True)
    report, state = state_dir / 'report.txt', state_dir / 'sent.json'
    report.write_text(render(findings) + '\n', encoding='utf-8')
    try:
        sent = json.loads(state.read_text(encoding='utf-8-sig'))
    except (OSError, ValueError):
        sent = {'at': 0, 'keys': []}
    keys = [f'{category}:{key}' for category, key, _ in findings]
    if not keys or (not set(keys) - set(sent['keys']) and now - sent['at'] < REMIND_H * 3600):
        print(json.dumps({'wakeAgent': False}))
        return
    state.write_text(json.dumps({'at': now, 'keys': keys}), encoding='utf-8')
    print(f'Merge sweep: {len(keys)} stragglers. Full list: {report}\n{render(findings, SHOWN)}\n'
          'Merge, clear, or park with: git config branch.<name>.parked "<reason>". Delete nothing unmerged '
          'without Gwen or Noah deciding.')


def main(argv=None):
    home = Path(os.environ.get('HERMES_HOME') or Path.home() / '.hermes')
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--repo', default=str(Path.home() / 'GitHub' / 'Pantheon'))
    parser.add_argument('--gh-repo', default='strnadchristopher/Pantheon')
    parser.add_argument('--base', default='origin/beta')
    parser.add_argument('--gate', action='store_true')
    parser.add_argument('--no-fetch', action='store_true')
    args = parser.parse_args(argv)
    now = time.time()
    failed = [] if args.no_fetch else run(['git', 'fetch', '--quiet', '--prune', 'origin'], args.repo, 300)
    findings = sweep(Repo(args.repo, args.base), home, args.gh_repo, now)
    if failed and failed.returncode:
        findings.insert(0, ('error', 'fetch', 'git fetch failed, so this list may be out of date'))
    if args.gate:
        gate(findings, home / 'state' / 'merge-sweep', now)
    else:
        print(render(findings) or 'Nothing to report.')


if __name__ == '__main__':
    main()
