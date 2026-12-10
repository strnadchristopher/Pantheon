"""Discover linked checkouts and evaluate checkout or build-only reclamation."""

from __future__ import annotations

import logging
import os
import stat
import subprocess
from collections.abc import Iterator
from dataclasses import dataclass, field
from pathlib import Path

from agent.janitor import git_safety
from agent.janitor.ledger import Snapshot, _mounts_within, safe_stat, snapshot
from agent.janitor.policy import DAY, Entry, Kind

logger = logging.getLogger(__name__)
OBSERVATION_ERRORS = (OSError, RuntimeError, ValueError, subprocess.SubprocessError)

HOUR = 3600
# A short quiet period avoids stripping freshly prepared work between processes.
# Disk pressure never accelerates an unmerged checkout's retention.
PRESSURE_MIN_AGE = HOUR


def implicit_roots(entries: list[Entry], workspaces: list[Path]) -> dict[Path, Path]:
    """Only infer the canonical directory used by -w, Kanban and subagents."""
    sources = {entry.repo for entry in entries if entry.repo is not None}.union(workspaces)
    repos = set()
    for source in sources:
        try:
            records = git_safety.worktrees(source)
            if records and "bare" not in records[0]:
                repos.add(Path(records[0]["worktree"]))
        except OBSERVATION_ERRORS:
            continue
    return {repo / ".worktrees": repo for repo in sorted(repos)}


def _pointers(root: Path) -> Iterator[Path]:
    if not root.is_dir() or root.resolve() != root:
        return
    for directory, dirs, files in os.walk(root):
        path = Path(directory)
        if ".git" in files and path != root:
            yield path
            # Git registrations reveal sibling or nested lanes of the same repo.
            # Walking a checkout's source and dependency trees for more roots is unnecessary.
            dirs[:] = [name for name in dirs if name == ".worktrees"]
        elif ".git" in dirs:
            dirs.remove(".git")


def discover(roots: dict[Path, Path | None], known: set[Path], now: float) -> Iterator[Entry]:
    registrations: dict[Path, list[dict[str, str]]] = {}
    for root, repo in roots.items():
        if root.resolve() != root or not root.is_dir():
            continue
        for path in _pointers(root) if repo is None else _registered_paths(repo, registrations):
            if not path.is_relative_to(root) or path == root:
                continue
            try:
                admin = git_safety.linked_admin(path)
                records = registrations.get(admin.parent.parent)
                if records is None:
                    records = registrations[admin.parent.parent] = git_safety.worktrees(path)
                for record in records[1:]:
                    candidate = Path(record["worktree"])
                    if candidate in known or candidate == root or not candidate.is_relative_to(root):
                        continue
                    try:
                        entry = _adopt(candidate, records, admin.parent.parent, root, now)
                    except OBSERVATION_ERRORS:
                        logger.debug("Could not adopt linked worktree %s", candidate, exc_info=True)
                        continue
                    known.add(candidate)
                    yield entry
            except OBSERVATION_ERRORS:
                logger.debug("Could not verify linked worktree %s", path, exc_info=True)


def _registered_paths(repo: Path, cache: dict[Path, list[dict[str, str]]]) -> Iterator[Path]:
    try:
        common = git_safety.common_dir(repo)
        if common not in cache:
            cache[common] = git_safety.worktrees(repo)
        yield from (Path(record["worktree"]) for record in cache[common][1:])
    except OBSERVATION_ERRORS:
        logger.debug("Could not list worktrees for %s", repo, exc_info=True)


def _adopt(path: Path, records: list[dict[str, str]], common: Path, root: Path, now: float) -> Entry:
    info = safe_stat(path)
    repo = Path(records[0]["worktree"])
    if git_safety.linked_admin(path).parent.parent != common:
        raise git_safety.UnverifiedGit("linked worktree does not belong to the expected repository")
    record = git_safety.linked_record(records, path)
    # First observation is provenance, rather than activity. Live Git and filesystem
    # timestamps let the first pass reclaim a checkout that has already been idle.
    return Entry(path, Kind.WORKTREE, "adopted", "located beneath an agent worktree root", now, 0,
                 info.st_dev, info.st_ino, repo=repo, branch=git_safety.branch_name(record), adopted_root=root)


@dataclass
class Files:
    path: Path
    modified: float = 0
    directories: set[Path] = field(default_factory=set)

    def visit(self, path: Path, info: os.stat_result) -> None:
        self.modified = max(self.modified, info.st_ctime, info.st_mtime)
        if path != self.path and stat.S_ISDIR(info.st_mode):
            self.directories.add(path.relative_to(self.path))

    def scan_without_crossing_mounts(self) -> None:
        """If the checkout cannot be removed whole, still inspect safe build subtrees."""
        device = self.path.lstat().st_dev
        mounts = _mounts_within(self.path)
        pending = [self.path]
        while pending:
            path = pending.pop()
            info = path.lstat()
            if path in mounts or info.st_dev != device:
                continue
            self.visit(path, info)
            if stat.S_ISDIR(info.st_mode) and (path == self.path or not os.path.lexists(path / ".git")):
                pending.extend(child for child in path.iterdir() if child.name != ".git")


@dataclass
class Checkout:
    record: dict[str, str]
    repo: Path
    modified: float
    state: Snapshot | None
    outputs: set[Path]
    blocker: str | None = None


def _approved_outputs(path: Path, directories: set[Path], tracked_dirs: set[Path],
                      names: list[str]) -> set[Path]:
    approved: set[Path] = set()
    candidates = [path for path in directories - tracked_dirs if path.name in names]
    for relative in sorted(candidates, key=lambda item: (len(item.parts), item)):
        if approved.isdisjoint(relative.parents):
            if _is_ignored(path, relative):
                approved.add(relative)
    return approved


def _is_ignored(worktree: Path, relative: Path) -> bool:
    # Git stats the directory itself. A trailing slash can match `folder/*`
    # and falsely classify a directory whose children alone are ignored.
    result = git_safety.git(worktree, "check-ignore", "-q", "--", relative.as_posix(), optional=True)
    if result.returncode not in (0, 1):
        raise git_safety.UnverifiedGit("Git could not verify ignored build output")
    return result.returncode == 0


def _content_blocker(worktree: Path, directories: set[Path], tracked_dirs: set[Path],
                     approved: set[Path]) -> str | None:
    for change in git_safety.status(worktree, ignored=True).split("\0"):
        if not change:
            continue
        if not change.startswith("!! "):
            return "checkout has uncommitted or untracked files"
        path = Path(change[3:])
        if path not in approved and approved.isdisjoint(path.parents):
            return f"checkout has ignored content outside rebuildable folders ({path})"
    # Git omits empty directories. Require each directory to be a tracked
    # ancestor or part of a verified rebuildable output before removing it.
    extra = directories - tracked_dirs - approved
    if any(approved.isdisjoint(path.parents) for path in extra):
        return "checkout contains an untracked directory outside rebuildable folders"
    return None


def inspect(entry: Entry, names: list[str]) -> Checkout:
    record, admin, repo = git_safety.verify_checkout(entry)
    files = Files(entry.path)
    blocker = None
    try:
        state = snapshot(entry.path, linked_worktree=True, visit=files.visit)
    except OSError as exc:
        blocker = str(exc)
        state = None
        files = Files(entry.path)
        files.scan_without_crossing_mounts()

    indexed = [item for item in git_safety.git(entry.path, "ls-files", "-v", "-z").stdout.split("\0") if item]
    tracked_dirs = {parent for item in indexed for parent in Path(item[2:]).parents}
    approved = _approved_outputs(entry.path, files.directories, tracked_dirs, names)
    if any(item[0] == "S" or item[0].islower() for item in indexed):
        blocker = "checkout has index flags that may hide uncommitted changes"
    blocker = blocker or _content_blocker(entry.path, files.directories, tracked_dirs, approved)
    modified = max(entry.last_used, files.modified, git_safety.checkout_activity(admin))
    return Checkout(record, repo, modified, state, {entry.path / path for path in approved}, blocker)


@dataclass(frozen=True)
class BuildSnapshot:
    state: Snapshot
    ancestors: dict[Path, tuple[int, int]]


def build_snapshot(parent: Entry, path: Path, names: list[str]) -> BuildSnapshot:
    relative = path.relative_to(parent.path)
    if path == parent.path or path.name not in names:
        raise OSError("path is outside the worktree or its name is not configured as rebuildable")
    if not stat.S_ISDIR(safe_stat(path).st_mode):
        raise OSError("build output is not a real directory")
    ancestors = [item for item in path.parents if item != parent.path and item.is_relative_to(parent.path)]
    if (any(os.path.lexists(item / ".git") or item.is_mount() for item in ancestors)
            or any(path.is_relative_to(mount) for mount in _mounts_within(parent.path))):
        raise OSError("build output is inside a nested repository or mount")
    identities = {}
    for ancestor in [*ancestors, parent.path]:
        info = safe_stat(ancestor)
        identities[ancestor] = (info.st_dev, info.st_ino)
    if identities[parent.path] != (parent.device, parent.inode):
        raise OSError("containing worktree identity changed after inspection")

    rules = [ancestor.relative_to(parent.path) / ".gitignore" for ancestor in identities]
    tracked = git_safety.git(parent.path, "--literal-pathspecs", "ls-files", "-v", "-z", "--",
                             relative.as_posix(), *(rule.as_posix() for rule in rules))
    indexed = {Path(item[2:]): item[0] for item in tracked.stdout.split("\0") if item}
    if any(item.is_relative_to(relative) for item in indexed) or not _is_ignored(parent.path, relative):
        raise OSError("build output overlaps tracked or non-ignored files")
    # Git can use a .gitignore that is itself ignored or hidden from status by an index flag.
    if any(os.path.lexists(parent.path / rule) and indexed.get(rule) != "H" for rule in rules):
        raise OSError("build output depends on an untracked or hidden .gitignore")
    if git_safety.status(parent.path, relative, *rules):
        raise OSError("build output or its .gitignore has uncommitted changes")
    return BuildSnapshot(snapshot(path), identities)
