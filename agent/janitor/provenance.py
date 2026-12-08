"""Record artifacts at the operations that created them, never by name alone."""

from __future__ import annotations

import logging
import json
import os
import sqlite3
import subprocess
import time
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

from agent.janitor import git_safety
from agent.janitor.disk import command_segments, shell_words
from agent.janitor.ledger import Ledger, canonical, record_created, touch
from agent.janitor.policy import Kind
from agent.memory_provider import ctx_bound
from hermes_constants import get_hermes_home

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


def _absent(path: Path) -> bool:
    return not os.path.lexists(path) and path.resolve() == path


def _commands(command: str, cwd: Path):
    """Yield conservative literal command/cwd pairs for output attribution."""
    for segment in command_segments(shell_words(command)):
        if segment[0] == "cd":
            if len(segment) != 2 or "$" in segment[1] or segment[1].startswith("-"):
                return
            cwd = canonical(cwd / segment[1])
        else:
            tool = Path(segment[0]).name
            if tool in ("git", "mkdir", "mktemp") or _producer_outputs(tool, segment[1:]):
                yield cwd, segment


def _output_kind(name: str) -> Kind | None:
    if name in _BUILD_NAMES:
        return Kind.BUILD
    if name in _CACHE_NAMES:
        return Kind.CACHE
    return None


def _producer_outputs(tool: str, args: list[str]) -> tuple[str, ...]:
    if tool in ("cargo", "mvn", "mvnw"):
        return ("target",)
    if tool in ("npm", "pnpm", "yarn", "bun"):
        return ("dist",) if "build" in args else ("node_modules",)
    if tool.startswith("python") or tool in ("pytest", "ruff", "mypy"):
        return (".venv",) if "venv" in args else _CACHE_NAMES
    if tool in ("make", "gmake", "ninja", "tsc", "vite", "webpack", "cmake"):
        return ("target", "dist")
    return ()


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
            self._stage_worktree(cwd, words)
            return
        # Record workspace provenance separately from the generated path. The
        # retention pass cannot remove a build in an unregistered worktree.
        with ledger.connect() as db:
            parent = next((entry for path in (cwd, *cwd.parents)
                           if (entry := ledger.get(db, path))
                           and entry.kind in (Kind.WORKTREE, Kind.SCRATCH)), None)
        if tool == "mktemp" and ("-d" in words or "--directory" in words):
            profile_scratch = (get_hermes_home() / "cache" / "scratch").resolve()
            self.mktemp_roots.update((cwd, profile_scratch, Path(tempfile.gettempdir()).resolve()))
            return
        workspace = parent.path if parent else cwd
        worktree = workspace if parent is None or parent.kind is Kind.WORKTREE else None
        if tool == "mkdir":
            self._stage_mkdir(cwd, workspace, worktree, words[1:])
            return
        roots = {cwd, workspace}
        names = _producer_outputs(tool, words[1:])
        if "__pycache__" in names and parent is not None and parent.kind is Kind.WORKTREE:
            paths = git_safety.git(workspace, "ls-files", "-z", "--", "*.py").stdout.split("\0")
            roots.update((workspace / name).parent for name in paths if name)
        for directory in roots:
            for name in names:
                path = directory / name
                kind = _output_kind(name)
                if kind and _absent(path):
                    self.outputs.add(Output(path, kind, "terminal build or test", worktree))

    def _stage_worktree(self, cwd: Path, words: list[str]) -> None:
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

    def _stage_mkdir(self, cwd: Path, workspace: Path, worktree: Path | None, paths: list[str]) -> None:
        for word in paths:
            if word.startswith("-"):
                continue
            if word.startswith(("$TMPDIR/", "${TMPDIR}/")):
                scratch = (get_hermes_home() / "cache" / "scratch").resolve()
                path = canonical(scratch / word.split("/", 1)[1])
                if path.is_relative_to(scratch) and _absent(path):
                    self.outputs.add(Output(path, Kind.SCRATCH, "terminal scratch directory"))
            elif not any(char in word for char in "$*?[]"):
                path = canonical(cwd / word)
                kind = _output_kind(path.name)
                if path.is_relative_to(workspace) and _absent(path) and kind:
                    self.outputs.add(Output(path, kind, "terminal mkdir", worktree))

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



def finish_background_capture(session) -> None:
    with session._lock:
        callback = getattr(session, "_cleanup_provenance_callback", None)
        session._cleanup_provenance_callback = None
    if callback is not None:
        try:
            callback()
        except _ERRORS:
            logger.debug("Could not record completed terminal artifacts", exc_info=True)


def record_terminal_result(raw: str, capture: TerminalCapture | None, cwd: Path | None,
                           creator_session: str, *, background: bool = False) -> None:
    if capture is None or cwd is None:
        return
    touch(cwd)
    if not (capture.outputs or capture.targets or capture.mktemp_roots):
        return
    body = json.loads(raw)
    process_id = body.get("session_id")
    if process_id and (background or body.get("status") == "yielded_to_background"):
        from terminal_backends.process_registry import process_registry

        if session := process_registry.get(process_id):
            with session._lock:
                session._cleanup_provenance_callback = ctx_bound(
                    lambda: capture.finish(creator_session, session.output_buffer),
                )
                exited = session.exited
            if exited:
                finish_background_capture(session)
    elif body.get("exit_code") is not None:
        capture.finish(creator_session, body.get("output") or "")
