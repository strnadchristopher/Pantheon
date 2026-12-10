"""Observe available blocks and guard admission to known high-write operations."""

from __future__ import annotations

import logging
import os
import shlex
import shutil
import sqlite3
import time
from dataclasses import asdict, dataclass
from datetime import UTC, datetime
from enum import IntEnum
from pathlib import Path

from agent.janitor.ledger import Ledger, canonical
from agent.janitor.service import OBSERVATION_ERRORS, Settings, run, settings, summarize
from hermes_cli.config_backend import ConfigBackendUnavailable
from hermes_constants import get_hermes_home

logger = logging.getLogger(__name__)
MIB = 2**20


class Level(IntEnum):
    WARN = 1
    ACT = 2
    CRITICAL = 3


@dataclass(frozen=True)
class DiskState:
    level: Level
    path: str
    free_bytes: int
    message: str

    @property
    def critical(self) -> bool:
        return self.level is Level.CRITICAL

    def result(self) -> dict:
        return {**asdict(self), "level": self.level.name.lower()}


def _free(path: Path) -> int:
    if not hasattr(os, "statvfs"):
        return shutil.disk_usage(path).free
    info = os.statvfs(path)
    return info.f_bavail * (info.f_frsize or info.f_bsize)


def probe(config: Settings, paths: list[Path]) -> DiskState | None:
    levels = ((Level.CRITICAL, config.critical_mib), (Level.ACT, config.act_mib),
              (Level.WARN, config.warn_mib))
    worst = None
    for path in paths:
        try:
            candidate = path.absolute()
            while not candidate.exists() and candidate.parent != candidate:
                candidate = candidate.parent
            free = _free(candidate)
        except OSError:
            continue
        for level, limit in levels:
            if free < limit * MIB:
                key = (-int(level), free)
                if worst is None or key < worst[0]:
                    name = level.name.lower()
                    message = f"Disk space is {name} on {candidate} ({free // MIB} MiB available)."
                    if level is Level.CRITICAL:
                        message += " Builds, clones, and model downloads are paused until space is available."
                    worst = key, DiskState(level, str(candidate), free, message)
                break
    return worst[1] if worst else None


def _configured_roots(config: Settings) -> list[Path]:
    return [canonical(Path(root)) for root in config.worktree_roots]


def observe(*paths: Path, config: Settings | None = None, on_summary=None) -> DiskState | None:
    config = config or settings()
    ledger = Ledger()
    with ledger.connect() as db:
        targets = ([get_hermes_home(), *paths, *_configured_roots(config)]
                   if paths else watched_paths(ledger, db, config))
    state = probe(config, targets)
    if state is None or state.level is Level.WARN or not config.enabled:
        return state
    try:
        with ledger.locked(), ledger.connect(write=True) as db:
            last = ledger.state(db, "pressure_check") or 0
            now = time.time()
            if now - last < 300:
                return state
            ledger.set_state(db, "pressure_check", now)
            db.commit()
            result = run(apply=True, automatic=True, pressure=True, source="disk pressure",
                         ledger=ledger, config=config, protected=paths, now=now)
            ledger.set_state(db, "idle", {"last_run_at": datetime.fromtimestamp(now, UTC).isoformat()})
        summarize(result, on_summary)
    except (*OBSERVATION_ERRORS, sqlite3.Error):
        logger.warning("Cleanup under disk pressure could not complete", exc_info=True)
    return probe(config, targets)


def admit_heavy(path: Path) -> DiskState | None:
    state = observe(path)
    if state:
        if state.critical:
            raise OSError(state.message)
        logger.warning("%s", state.message)
    return state


_BUILD_TOOLS = {
    "make", "gmake", "ninja", "bazel", "bazelisk", "gradle", "gradlew", "mvn", "mvnw", "vite",
    "webpack", "tsc", "meson", "xcodebuild", "rustc", "msbuild", "pytest",
}
_HEAVY_SUBCOMMANDS = {
    "cargo": {"build", "test", "bench", "install", "run", "check", "fetch", "clippy"},
    "git": {"clone"},
    "go": {"build", "test", "install", "run", "mod"},
    "dotnet": {"build", "test", "publish", "restore", "run"},
    "uv": {"sync", "build", "pip", "venv", "tool"},
    "pip": {"install", "wheel", "download"},
    "pip3": {"install", "wheel", "download"},
    "npm": {"install", "i", "add", "ci", "build", "exec", "rebuild", "update"},
    "pnpm": {"install", "i", "add", "build", "dlx", "rebuild", "update"},
    "yarn": {"install", "add", "build", "dlx", "up"},
    "bun": {"install", "add", "build", "x"},
    "ollama": {"pull", "run", "create"},
    "hf": {"download"},
    "huggingface-cli": {"download"},
    "docker": {"build", "buildx", "pull"},
    "podman": {"build", "pull"},
    "cmake": {"--build", "--install", "-B"},
}


def shell_words(command: str) -> list[str]:
    lexer = shlex.shlex(command, posix=True, punctuation_chars=";&|()\n")
    lexer.whitespace = " \t\r"
    lexer.whitespace_split = True
    return list(lexer)


def command_segments(words: list[str]):
    start = 0
    for end, word in enumerate([*words, ";"]):
        if word and all(char in ";&|()\n" for char in word):
            if start < end:
                yield words[start:end]
            start = end + 1


def _heavy_segment(words: list[str], depth: int) -> bool:
    index = 0
    while index < len(words):
        word = words[index]
        if "=" in word or Path(word).name in {"env", "command", "time", "sudo", "nohup"}:
            index += 1
        else:
            break
    if index == len(words):
        return False
    tool = Path(words[index]).name.removesuffix(".exe").lower()
    args = words[index + 1:]
    if tool == "git":
        while args and args[0].startswith("-"):
            args = args[2:] if args[0] in {"-C", "-c", "--git-dir", "--work-tree"} else args[1:]
        if args[:2] in (["worktree", "add"], ["submodule", "add"], ["submodule", "update"],
                       ["lfs", "pull"], ["lfs", "fetch"]):
            return True
    if tool in _BUILD_TOOLS or (args and args[0] in _HEAVY_SUBCOMMANDS.get(tool, ())):
        return True
    if tool in ("npm", "pnpm", "yarn", "bun") and args[:2] == ["run", "build"]:
        return True
    if tool.startswith("python") and args[:2] == ["-m", "pip"]:
        return bool(len(args) > 2 and args[2] in _HEAVY_SUBCOMMANDS["pip"])
    if tool.startswith("python") and args[:2] in (["-m", "venv"], ["-m", "build"], ["-m", "pytest"]):
        return True
    return bool(
        depth and tool in ("bash", "sh", "zsh") and len(args) > 1
        and args[0] in ("-c", "-lc") and heavy_command(args[1], depth=depth - 1)
    )


def heavy_command(command: str, *, depth: int = 4) -> bool:
    try:
        return any(_heavy_segment(segment, depth) for segment in command_segments(shell_words(command)))
    except ValueError:
        return False


def watched_paths(ledger: Ledger, db, config: Settings) -> list[Path]:
    watched = ledger.state(db, "workspaces") or {}
    return [get_hermes_home(), Path.cwd(), *_configured_roots(config), *(Path(path) for path in watched),
            *(entry.path for entry in ledger.entries(db))]


def watch_workspace(ledger: Ledger, workspace: Path) -> None:
    if not workspace.is_dir():
        return
    path = str(workspace.resolve())
    with ledger.connect() as db:
        tracked = ledger.state(db, "workspaces") or {}
        if time.time() - tracked.get(path, 0) < 3600:
            return
    with ledger.locked(), ledger.connect(write=True) as db:
        tracked = ledger.state(db, "workspaces") or {}
        tracked[path] = time.time()
        latest = sorted(tracked, key=tracked.get, reverse=True)[:32]
        ledger.set_state(db, "workspaces", {key: tracked[key] for key in latest})

def terminal_state(cwd: str, *, local: bool, mounted: str | None) -> DiskState | None:
    targets = [Path(cwd or ".").expanduser()] if local else ([Path(mounted)] if mounted else [])
    try:
        state = observe(*targets)
    except (*OBSERVATION_ERRORS, sqlite3.Error, ConfigBackendUnavailable):
        logger.debug("Disk probe did not complete", exc_info=True)
        return probe(Settings.validate({}), [get_hermes_home(), *targets])
    if state is None or not state.critical:
        try:
            for target in targets:
                watch_workspace(Ledger(), target)
        except (*OBSERVATION_ERRORS, sqlite3.Error):
            logger.debug("Could not retain workspace disk watch", exc_info=True)
    return state
