"""Prune Git's missing-worktree metadata only when the whole prune is attributable."""

from __future__ import annotations

import os
from collections import defaultdict
from datetime import UTC, datetime
from pathlib import Path

from agent.idle_schedule import _owner_alive
from agent.janitor import git_safety
from agent.janitor.ledger import snapshot
from agent.janitor.policy import DAY, Kind
from agent.janitor.service import OBSERVATION_ERRORS, Result


def _candidate(repo: Path, admin: Path, entry, config, now: float, purge: bool):
    if entry.owner and _owner_alive(entry.owner) is not False:
        raise git_safety.UnverifiedGit("worktree owner is still live or cannot be verified")
    metadata = snapshot(admin)
    if not purge and now - max(entry.last_used, metadata.modified) < config.retain_days * DAY:
        raise git_safety.UnverifiedGit("worktree metadata was used recently")
    record = git_safety.worktree_record(entry)
    if "locked" in record or "prunable" not in record:
        raise git_safety.UnverifiedGit("Git has not marked the worktree prunable")
    index = git_safety.git(repo, f"--git-dir={admin}", f"--work-tree={repo}",
                           "diff", "--no-ext-diff", "--cached", "--quiet", "HEAD", "--", optional=True)
    if index.returncode != 0 or any((admin / marker).exists() for marker in (
        "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-apply", "rebase-merge", "sequencer", "index.lock",
    )):
        raise git_safety.UnverifiedGit("missing worktree has staged changes or an operation in progress")
    if git_safety.has_stash(repo) or git_safety.open_pull_request(repo, entry.branch or ""):
        raise git_safety.UnverifiedGit("missing worktree has a protected stash or pull request")
    git_safety.pushed_reason(repo, record["HEAD"])
    return metadata


def prune_missing(ledger, db, entries, config, now: float, *, apply: bool, purge: bool) -> list[Result]:
    repos = defaultdict(dict)
    rows = []
    for entry in entries:
        if entry.kind is Kind.WORKTREE and entry.repo and not os.path.lexists(entry.path):
            repos[entry.repo][entry.path] = entry
    for repo, missing in repos.items():
        try:
            common = Path(git_safety.output(repo, "rev-parse", "--path-format=absolute", "--git-common-dir"))
            admin_root = common / "worktrees"
            if not admin_root.is_dir() or admin_root.resolve() != admin_root:
                continue
            cutoff = datetime.fromtimestamp(now - (0 if purge else config.retain_days * DAY), UTC)
            expiry = "--expire=" + cutoff.isoformat()
            def preview_prune():
                result = git_safety.git(repo, "worktree", "prune", "--dry-run", "--verbose", expiry)
                return (result.stdout + result.stderr).strip()

            preview = preview_prune()
            if not preview:
                continue
            verified = []
            for line in preview.splitlines():
                prefix = line.split(": ", 1)[0]
                name = prefix.removeprefix("Removing worktrees/")
                if name == prefix or Path(name).name != name or name in (".", ".."):
                    raise git_safety.UnverifiedGit("Git reported unrecognized prune metadata")
                admin = admin_root / name
                pointer = admin / "gitdir"
                if pointer.is_symlink() or pointer.stat().st_size > 4096 or admin.resolve() != admin:
                    raise git_safety.UnverifiedGit("Git metadata pointer is unsafe")
                target = Path(pointer.read_text(encoding="utf-8").strip())
                entry = missing.get(target.parent)
                if entry is None or target.name != ".git" or os.path.lexists(entry.path):
                    raise git_safety.UnverifiedGit("Git prune also includes an unowned worktree")
                verified.append((admin, entry, _candidate(repo, admin, entry, config, now, purge)))
            if apply:
                for admin, entry, state in verified:
                    if os.path.lexists(entry.path) or snapshot(admin) != state:
                        raise git_safety.UnverifiedGit("Git prune candidates changed")
                    db.execute(
                        "INSERT INTO audit (at, kind, path, session, reason, bytes_freed) VALUES (?, ?, ?, ?, ?, ?)",
                        (now, "git metadata", str(admin), entry.session, "pruned owned missing worktree", state.bytes),
                    )
                if preview_prune() != preview:
                    raise git_safety.UnverifiedGit("Git prune candidates changed")
                git_safety.git(repo, "worktree", "prune", expiry)
                for _, entry, _ in verified:
                    db.execute("DELETE FROM resources WHERE path = ?", (str(entry.path),))
                db.commit()
            rows.extend(Result(str(admin), "git metadata", "prune owned missing worktree",
                               "remove" if apply else "would remove", state.bytes)
                        for admin, _, state in verified)
        except OBSERVATION_ERRORS as exc:
            if apply:
                db.rollback()
            rows.append(Result(str(repo), "git metadata", f"cannot safely run Git prune: {exc}", "keep"))
    return rows
