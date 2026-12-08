"""Observe workspace changes during the admitted turn using the existing git probe."""

from __future__ import annotations

import time
from contextlib import contextmanager
from pathlib import Path

from agent.activity_ledger import ActivityEvent, ActivityKind, ActivityLedger
from terminal_backends.hosted_scope import hosted_scope
from terminal_backends.terminal_scope import terminal_env
from tui_gateway.git_probe import repo_root, run_git


def _working_tree(root: str) -> dict[str, tuple[str, int, int]]:
    result = {}
    rows = run_git(root, "status", "--porcelain=v2", "-z", "--untracked-files=all", "--no-renames")
    for row in rows.split("\0")[:512]:
        splits = {"1": 8, "u": 10, "?": 1}.get(row[:1])
        if splits is None or len(parts := row.split(" ", splits)) != splits + 1:
            continue
        path = parts[-1]
        try:
            stat = (Path(root) / path).lstat()
            result[path] = (" ".join(parts[:2]), stat.st_mtime_ns, stat.st_size)
        except OSError:
            result[path] = (" ".join(parts[:2]), 0, 0)
    return result


@contextmanager
def observe_workspace(session_id: str, cwd: str):
    local = hosted_scope() is None and terminal_env("TERMINAL_ENV", "local").lower() == "local"
    root = repo_root(cwd) if session_id and cwd and local else ""
    if not root:
        yield
        return

    ledger = ActivityLedger(session_id)
    before = _working_tree(root)
    head = run_git(root, "rev-parse", "HEAD")
    try:
        yield
    finally:
        after = _working_tree(root)
        changes = {path for path in before.keys() | after.keys() if before.get(path) != after.get(path)}
        tip = run_git(root, "rev-parse", "HEAD")
        commits = ()
        if tip and tip != head:
            revset = f"{head}..{tip}" if head else tip
            commits = tuple(run_git(root, "rev-list", "--max-count=20", revset).splitlines())
            changed = (run_git(root, "diff", "--name-only", "--no-ext-diff", "-z", head, tip) if head
                       else run_git(root, "ls-tree", "-r", "--name-only", "-z", tip))
            changes.update(path for path in changed.split("\0") if path)
        if commits or changes:
            ledger.append(ActivityEvent(
                ActivityKind.WORKSPACE, "Git workspace", time.time(),
                detail="Changes observed during the turn", files_changed=tuple(path[:256] for path in sorted(changes)[:50]),
                commits=commits,
            ))


def record_file_activity(session_id: str | None, paths: list[str], bytes_written: int | None) -> None:
    if session_id and paths:
        ActivityLedger(session_id).append(ActivityEvent(
            ActivityKind.WORKSPACE, "Files changed", time.time(),
            bytes_written=bytes_written, files_changed=tuple(path[:256] for path in paths[:50]),
        ))
