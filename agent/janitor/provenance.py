"""Record artifacts at the operations that created them, never by name alone."""

from __future__ import annotations

import logging
import os
import sqlite3
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path

from agent.janitor import git_safety
from agent.janitor.disk import heavy_command, shell_words
from agent.janitor.ledger import Ledger, canonical, record_created
from agent.janitor.policy import Kind

logger = logging.getLogger(__name__)

_BUILD_NAMES = ("target", "node_modules", "dist", ".venv")
_CACHE_NAMES = ("__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache")
_ERRORS = (OSError, RuntimeError, sqlite3.Error, ValueError, subprocess.SubprocessError)


def creator(fallback: str = "hermes") -> str:
    from approval.gate import get_current_session_key
    from gateway.session_context import get_session_env

    return get_session_env("HERMES_SESSION_ID", "") or get_current_session_key(default="") or fallback


def record_worktree(path: Path, repo: Path, branch: str, session: str, purpose: str, **details) -> None:
    record_created(path, Kind.WORKTREE, session, purpose, repo=repo, branch=branch, **details)


def touch(path: Path) -> None:
    try:
        Ledger().touch(path)
    except _ERRORS:
        logger.debug("Cleanup last-used update failed for %s", path, exc_info=True)


def _absent(path: Path) -> bool:
    return not os.path.lexists(path) and path.resolve() == path


def _commands(command: str, cwd: Path):
    """Yield conservative literal command/cwd pairs for output attribution."""
    words = shell_words(command)
    start = 0
    for end, word in enumerate([*words, ";"]):
        if not word or any(char not in ";&|()\n" for char in word):
            continue
        segment = words[start:end]
        start = end + 1
        if not segment:
            continue
        if segment[0] == "cd":
            if len(segment) != 2 or "$" in segment[1] or segment[1].startswith("-"):
                return
            cwd = canonical(cwd / segment[1])
        elif Path(segment[0]).name in ("git", "mkdir", "mktemp") or heavy_command(" ".join(segment)):
            yield cwd, segment


@dataclass(frozen=True)
class Output:
    path: Path
    kind: Kind
    purpose: str
    worktree: Path | None = None


@dataclass
class TerminalCapture:
    outputs: set[Output]
    new_worktrees: dict[Path, set[str]]
    mktemp_roots: set[Path]
    started: float = field(default_factory=time.time)
    targets: dict[Path, set[Path]] = field(default_factory=dict)

    @classmethod
    def before(cls, command: str, cwd: Path) -> TerminalCapture:
        capture = cls(set(), {}, set())
        ledger = Ledger()
        try:
            commands = list(_commands(command, cwd))
            for directory, words in commands:
                if Path(words[0]).name != "mktemp" or shell_words(command) == words:
                    capture._stage(directory, words, ledger)
        except _ERRORS:
            logger.debug("Could not prepare terminal provenance", exc_info=True)
        return capture

    def _stage(self, cwd: Path, words: list[str], ledger: Ledger) -> None:
        tool = Path(words[0]).name
        if tool == "git" and "worktree" in words and "add" in words:
            git_cwd = cwd
            for index, word in enumerate(words[1:], 1):
                if word == "-C" and index + 1 < words.index("worktree"):
                    git_cwd = canonical(git_cwd / words[index + 1])
            if git_cwd not in self.new_worktrees:
                self.new_worktrees[git_cwd] = {
                    record["worktree"] for record in git_safety.worktrees(git_cwd)
                }
            tail = iter(words[words.index("add") + 1:])
            for word in tail:
                if word in ("-b", "-B", "--reason"):
                    next(tail, None)
                elif not word.startswith("-"):
                    candidate = canonical(git_cwd / word)
                    if _absent(candidate) and not any(c in word for c in "$*?[]"):
                        self.targets.setdefault(git_cwd, set()).add(candidate)
                    break
            return
        # Take ownership of literal mkdir outputs only if the operation is in an
        # already attributed workspace. Shared project directories stay user-owned.
        with ledger.connect() as db:
            parent = next((entry for path in (cwd, *cwd.parents)
                           if (entry := ledger.get(db, path))
                           and entry.kind in (Kind.WORKTREE, Kind.SCRATCH)), None)
        if tool == "mktemp" and ("-d" in words or "--directory" in words):
            import tempfile

            self.mktemp_roots.update((cwd, Path(tempfile.gettempdir()).resolve()))
            return
        if parent is None:
            return
        if tool == "mkdir":
            for word in words[1:]:
                if word.startswith("-") or any(char in word for char in "$*?[]"):
                    continue
                path = canonical(cwd / word)
                if path.is_relative_to(parent.path) and _absent(path):
                    kind = (Kind.BUILD if path.name in _BUILD_NAMES else
                            Kind.CACHE if path.name in _CACHE_NAMES else Kind.SCRATCH)
                    self.outputs.add(Output(path, kind, "terminal mkdir",
                                            parent.path if parent.kind is Kind.WORKTREE else None))
            return
        if parent.kind is Kind.WORKTREE:
            roots = {cwd, parent.path}
            if any(word in ("pytest", "compileall", "py_compile") for word in words):
                paths = [os.fsdecode(name) for name in git_safety.git(
                    parent.path, "ls-files", "-z", "--", "*.py",
                ).stdout.split("\0") if name]
                roots.update((parent.path / name).parent for name in paths)
            for directory in roots:
                for name in (*_BUILD_NAMES, *_CACHE_NAMES):
                    path = directory / name
                    if _absent(path):
                        kind = Kind.BUILD if name in _BUILD_NAMES else Kind.CACHE
                        self.outputs.add(Output(path, kind, "terminal build or test", parent.path))

    def finish(self, session: str, output: str = "") -> None:
        for item in self.outputs:
            if item.path.is_dir():
                record_created(item.path, item.kind, session, item.purpose, worktree=item.worktree)
        for cwd, before in self.new_worktrees.items():
            try:
                records = git_safety.worktrees(cwd)
                if not records:
                    continue
                for record in records[1:]:
                    path = record["worktree"]
                    if path not in before and record.get("branch", "").startswith("refs/heads/"):
                        # Verify the command's destination separately from the repo listing.
                        # Other sessions can create linked worktrees concurrently.
                        if Path(path) in self.targets.get(cwd, ()):
                            record_worktree(Path(path), Path(records[0]["worktree"]),
                                            record["branch"].removeprefix("refs/heads/"),
                                            session, "terminal git worktree add")
            except _ERRORS:
                logger.debug("Could not record terminal worktree", exc_info=True)
        if self.mktemp_roots:
            lines = output.strip().splitlines()
            if len(lines) == 1:
                path = canonical(Path(lines[0])) if Path(lines[0]).is_absolute() else None
                try:
                    if (path and path.parent in self.mktemp_roots and path.is_dir()
                            and path.stat().st_ctime >= self.started):
                        record_created(path, Kind.SCRATCH, session, "terminal mktemp directory")
                except OSError:
                    logger.debug("Could not record terminal scratch", exc_info=True)

