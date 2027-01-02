"""Work a thread would leave behind by completing: uncommitted or unpushed changes in its own worktree.

A thread's own worktrees are the linked worktree it runs in and the ones its own commands added. The check
fails open: a missing folder, a git error or a slow repository never keeps a card from finishing.
"""
import json
import logging
from pathlib import Path
import re
import subprocess
import time

from persistence.conversation.messages import TranscriptRead, TranscriptView
from persistence.core.identity import MessageId

logger = logging.getLogger(__name__)

_BUDGET_S = 15
_CALL_S = 5
_PAGE = 500


def _git(cwd, deadline, *args, ok=(0,)):
    left = min(_CALL_S, deadline - time.monotonic())
    if left <= 0:
        raise TimeoutError('the leftover check ran out of time')
    done = subprocess.run(['git', '--no-optional-locks', *args], cwd=cwd, capture_output=True,
                          text=True, encoding='utf-8', errors='replace', stdin=subprocess.DEVNULL, timeout=left,
                          check=False)
    if done.returncode not in ok:
        raise OSError(f'git {args[0]} failed in {cwd}: {done.stderr.strip()}')
    return done.stdout.strip()


def _commands(store, sid):
    """Each shell step of the chat's own calls that adds a worktree."""
    for segment in store.lineage.chain(sid) or (sid,):
        after = MessageId(0)
        while True:
            page = store.messages.read_transcript(segment, TranscriptRead(
                view=TranscriptView.ALL, limit=_PAGE, after_id=after))
            for message in page:
                for call in (message.tool_calls or ()) if message.role == 'assistant' else ():
                    try:
                        args = json.loads(call['function']['arguments'])
                        text = args.get('command') or args.get('code') or ''
                    except (ValueError, KeyError, TypeError, AttributeError):
                        continue
                    yield from (step for step in re.split(r'[;\n&|]', str(text)) if 'worktree add' in step)
            if len(page) < _PAGE:
                break
            after = page[-1].id


def _adds(step, path, branch):
    forms = [path]
    home = str(Path.home())
    if path.startswith(home + '/'):
        forms += [prefix + path[len(home):] for prefix in ('~', '$HOME', '${HOME}')]
    if any(re.search(re.escape(form) + r'(?!/?[\w.-])', step) for form in forms):
        return True
    return bool(branch) and bool(re.search(r'\s-[bB]\s+["\']?' + re.escape(branch) + r'(?![\w./-])', step))


def _own_trees(store, sid, cwd, deadline):
    """``[(path, branch)]`` of the linked worktrees that are this chat's; never the main folder."""
    trees = []
    for block in _git(cwd, deadline, 'worktree', 'list', '--porcelain').split('\n\n'):
        fields = dict(line.partition(' ')[::2] for line in block.splitlines())
        if 'worktree' in fields:
            trees.append((fields['worktree'], fields.get('branch', '').removeprefix('refs/heads/')))
    linked = trees[1:]
    here = Path(cwd).resolve()
    inside = [tree for tree in trees if here.is_relative_to(tree[0])]
    running_in = max(inside, key=lambda tree: len(tree[0]), default=None)
    steps = list(_commands(store, sid))
    return [tree for tree in linked
            if Path(tree[0]).is_dir() and (tree == running_in or any(_adds(step, *tree) for step in steps))]


def _unpushed(path, base, deadline):
    if not _git(path, deadline, 'remote'):
        return 0
    count = int(_git(path, deadline, 'rev-list', '--count', 'HEAD', '--not', '--remotes'))
    if not count:
        return 0
    # A squash merge leaves commits on no remote although the base already holds their content.
    merged = _git(path, deadline, 'merge-tree', '--write-tree', base, 'HEAD', ok=(0, 1, 128))
    if merged and merged.split()[0] == _git(path, deadline, 'rev-parse', '--verify', '-q', f'{base}^{{tree}}',
                                            ok=(0, 1)):
        return 0
    return count


def leftovers(store, sid, base_branch):
    """``['<path> (branch x): 2 uncommitted files, 1 unpushed commit']``, empty when nothing is left."""
    found = []
    try:
        deadline = time.monotonic() + _BUDGET_S
        record = store.sessions.get(sid)
        cwd = record and record.cwd
        if not cwd or not Path(cwd).is_dir():
            return found
        if _git(cwd, deadline, 'rev-parse', '--is-inside-work-tree', ok=(0, 128)) != 'true':
            return found
        base = f'origin/{base_branch}' if base_branch else 'origin/HEAD'
        for path, branch in _own_trees(store, sid, cwd, deadline):
            if branch and _git(path, deadline, 'config', f'branch.{branch}.parked', ok=(0, 1)):
                continue
            changed = len(_git(path, deadline, 'status', '--porcelain').splitlines())
            unpushed = _unpushed(path, base, deadline)
            what = [f'{changed} uncommitted file{"s" * (changed > 1)}'] if changed else []
            what += [f'{unpushed} unpushed commit{"s" * (unpushed > 1)}'] if unpushed else []
            if what:
                found.append(f'{path} ({f"branch {branch}" if branch else "detached"}): {", ".join(what)}')
    except Exception:  # fail open: a card must never get stuck on this check
        logger.warning('Leftover check skipped for session %s', sid, exc_info=True)
        return []
    return found
