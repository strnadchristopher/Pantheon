"""Observe available blocks and guard admission to known high-write operations."""

from __future__ import annotations

import logging
import os
import shlex
import shutil
import sqlite3
import time
from dataclasses import asdict, dataclass
from enum import IntEnum
from pathlib import Path

from agent.janitor.ledger import Ledger
from agent.janitor.service import OBSERVATION_ERRORS, Settings, run, settings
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
    level: str
    path: str
    free_bytes: int
    message: str

    @property
    def critical(self) -> bool:
        return self.level == "critical"

    def result(self) -> dict:
        return asdict(self)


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
                    worst = key, DiskState(name, str(candidate), free, message)
                break
    return worst[1] if worst else None


def observe(*paths: Path, config: Settings | None = None) -> DiskState | None:
    config = config or settings()
    ledger = Ledger()
    with ledger.connect() as db:
        recorded = [entry.path for entry in ledger.entries(db)] if not paths else []
    targets = [get_hermes_home(), *(paths or (Path.cwd(), *recorded))]
    state = probe(config, targets)
    if state is None or state.level == "warn" or not config.enabled or not ledger.path.exists():
        return state
    try:
        with ledger.locked(), ledger.connect(write=True) as db:
            last = ledger.state(db, "pressure_check") or 0
            if time.time() - last < 300:
                return state
            ledger.set_state(db, "pressure_check", time.time())
            db.commit()
            run(apply=True, automatic=True, source="disk pressure", ledger=ledger, config=config)
    except (*OBSERVATION_ERRORS, sqlite3.Error):
        logger.warning("Cleanup under disk pressure could not complete", exc_info=True)
    return probe(config, targets)


def admit_heavy(path: Path) -> DiskState | None:
    state = observe(path)
    if state and state.critical:
        raise OSError(state.message)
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


def heavy_command(command: str) -> bool:
    try:
        words = shell_words(command)
    except ValueError:
        return False
    for index, word in enumerate(words):
        tool = Path(word).name.removesuffix(".exe").lower()
        args = words[index + 1:index + 5]
        if tool == "git" and ("worktree" in args and "add" in args
                              or "submodule" in args and {"update", "add"}.intersection(args)
                              or "lfs" in args and {"pull", "fetch"}.intersection(args)):
            return True
        if tool in _BUILD_TOOLS or _HEAVY_SUBCOMMANDS.get(tool, set()).intersection(args):
            return True
        if tool in ("npm", "pnpm", "yarn", "bun") and args[:2] == ["run", "build"]:
            return True
        if tool.startswith("python") and args[:2] in (["-m", "venv"], ["-m", "build"], ["-m", "pytest"], ["-m", "pip"]):
            return True
        if tool in ("bash", "sh", "zsh") and len(args) > 1 and args[0] in ("-c", "-lc") and heavy_command(args[1]):
            return True
    return False


def terminal_state(cwd: str, *, local: bool, mounted: str | None) -> DiskState | None:
    try:
        targets = [Path(cwd or ".")] if local else ([Path(mounted)] if mounted else [])
        return observe(*targets)
    except (*OBSERVATION_ERRORS, sqlite3.Error, ConfigBackendUnavailable):
        logger.debug("Disk probe did not complete", exc_info=True)
        return None
