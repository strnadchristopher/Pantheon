"""Plan and execute profile cleanup from fresh on-disk evidence."""

from __future__ import annotations

import logging
import os
import shutil
import sqlite3
import stat
import time
from collections import Counter, defaultdict
from collections.abc import Callable
from contextlib import ExitStack, nullcontext
from dataclasses import asdict, dataclass, replace
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from agent.idle_schedule import _owner_alive, interval_due
from agent.janitor import git_safety, worktrees
from agent.janitor.ledger import Ledger, Snapshot, canonical, safe_stat, snapshot
from agent.janitor.policy import DAY, Decision, Entry, Evidence, Kind, decide
from agent.janitor.worktrees import HOUR, OBSERVATION_ERRORS, PRESSURE_MIN_AGE
from hermes_cli.config import load_config_readonly
from hermes_cli.config_backend import ConfigBackendUnavailable
from hermes_cli.config_defaults_maintenance import CLEANUP_DEFAULTS
from hermes_cli.worktree_sweep import live_process_pids

logger = logging.getLogger(__name__)


@dataclass(frozen=True)
class Settings:
    enabled: bool
    retain_days: int
    scratch_days: int
    warn_mib: int
    act_mib: int
    critical_mib: int
    worktree_roots: list[str]
    rebuildable: list[str]
    merged_grace_hours: int
    worktree_days: int

    @classmethod
    def validate(cls, values: dict) -> Settings:
        merged: dict[str, Any] = CLEANUP_DEFAULTS | values
        for name, default in CLEANUP_DEFAULTS.items():
            if type(merged[name]) is not type(default):
                raise ValueError(f"cleanup.{name} must be a {type(default).__name__}")
        for name in ("retain_days", "scratch_days", "worktree_days", "merged_grace_hours"):
            if not 1 <= merged[name] <= 3650:
                raise ValueError(f"cleanup.{name} must be between 1 and 3650")
        if not 0 < merged["critical_mib"] < merged["act_mib"] < merged["warn_mib"] <= 2**31:
            raise ValueError("Disk thresholds must satisfy 0 < critical < act < warn, in MiB")
        for root in merged["worktree_roots"]:
            if not isinstance(root, str) or "\0" in root or not (root.startswith("~/") or Path(root).is_absolute()):
                raise ValueError("cleanup.worktree_roots must contain absolute paths or paths starting with ~/")
        for name in merged["rebuildable"]:
            if (not isinstance(name, str) or name in ("", ".", "..", ".git")
                    or any(char in name for char in "/\\\0")):
                raise ValueError("cleanup.rebuildable must contain directory names")
        for name in ("worktree_roots", "rebuildable"):
            merged[name] = list(merged[name])
        return cls(**{name: merged[name] for name in CLEANUP_DEFAULTS})


def settings() -> Settings:
    section = load_config_readonly().get("cleanup")
    try:
        return Settings.validate(section if isinstance(section, dict) else {})
    except (ValueError, RuntimeError):
        return replace(Settings.validate({}), enabled=False)


@dataclass
class Result:
    path: str
    kind: str
    reason: str
    action: str
    bytes: int = 0


def _owner_protection(entry: Entry) -> str | None:
    if entry.owner and _owner_alive(entry.owner) is not False:
        return "recorded owner is live or cannot be verified"
    return None


def _gone(path: Path) -> bool:
    try:
        path.lstat()
    except (FileNotFoundError, NotADirectoryError):
        return True
    except OSError:
        pass
    return False


def _require_identity(info: os.stat_result, expected: tuple[int, int]) -> None:
    if (info.st_dev, info.st_ino) != expected:
        raise OSError("path identity changed after inspection")


def _delete_path(path: Path, state: Snapshot, ancestors: dict[Path, tuple[int, int]] | None = None) -> None:
    expected = state.device, state.inode
    if not shutil.rmtree.avoids_symlink_attacks:
        info = safe_stat(path)
        _require_identity(info, expected)
        if not stat.S_ISREG(info.st_mode):
            raise OSError("safe recursive removal is unavailable on this platform")
        path.unlink()
        return

    # Pin the parent directory so recursive removal cannot follow a replacement ancestor.
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW  # windows-footgun: ok — fd-safe rmtree only
    directory = Path(path.anchor)
    with ExitStack() as opened:
        fd = os.open(directory, flags)
        opened.callback(os.close, fd)
        for part in path.parts[1:-1]:
            directory /= part
            fd = os.open(part, flags, dir_fd=fd)
            opened.callback(os.close, fd)
            if ancestors is not None and directory in ancestors:
                _require_identity(os.fstat(fd), ancestors[directory])

        info = os.stat(path.name, dir_fd=fd, follow_symlinks=False)
        _require_identity(info, expected)
        if stat.S_ISDIR(info.st_mode):
            target = os.open(path.name, flags, dir_fd=fd)
            opened.callback(os.close, target)
            _require_identity(os.fstat(target), expected)
            shutil.rmtree(path.name, dir_fd=fd)
        elif stat.S_ISREG(info.st_mode):
            os.unlink(path.name, dir_fd=fd)
        else:
            raise OSError("resource is no longer a regular file or directory")


def _assert_inactive(entry: Entry, path: Path | None = None) -> None:
    reason = _owner_protection(entry)
    if reason:
        raise OSError(reason)
    if live_process_pids([path or entry.path], command_line=True):
        raise OSError("resource is in use by a live process")


@dataclass
class CleanupPass:
    ledger: Ledger
    db: sqlite3.Connection | None
    config: Settings
    now: float
    apply: bool
    automatic: bool
    purge: bool
    pressure: bool
    active: set[Path]
    process_error: str | None

    def protection(self, entry: Entry) -> str | None:
        if self.process_error:
            return self.process_error
        if any(path.is_relative_to(entry.path) for path in self.active):
            return "resource is in use by a live process"
        return _owner_protection(entry)

    def action(self, entry: Entry, reason: str, state: Snapshot | None = None,
               remove: Callable[[], None] | None = None, *, record: dict[str, str] | None = None) -> Result:
        reason = entry.with_provenance(reason)
        if state is None or remove is None:
            return Result(str(entry.path), entry.kind.value, reason, "keep")
        if not self.apply:
            return Result(str(entry.path), entry.kind.value, reason, "would remove", state.bytes)
        audit_id = self.ledger.begin_removal(
            self.db, self.now, entry.kind.value, str(entry.path), entry.session, reason, state.bytes,
            repo=entry.repo if record else None, branch=git_safety.branch_name(record) if record else None,
            head=record["HEAD"] if record else None,
        )
        try:
            remove()
        except OBSERVATION_ERRORS as exc:
            self.ledger.finish_removal(self.db, audit_id, "error", reason=f"{reason}. Removal stopped ({exc})")
            return Result(str(entry.path), entry.kind.value, str(exc), "error")
        self.ledger.finish_removal(self.db, audit_id, "removed", resource=str(entry.path))
        return Result(str(entry.path), entry.kind.value, reason, "remove", state.bytes)

    def checkout_decision(self, entry: Entry, checkout: worktrees.Checkout) -> Decision:
        if checkout.blocker:
            return Decision(False, checkout.blocker)
        git_safety.protect_reachability(entry, checkout.record)
        assert entry.repo is not None
        merged = git_safety.merge_reason(entry.repo, checkout.record["HEAD"])
        if merged:
            hours = 1 if self.pressure else self.config.merged_grace_hours
            label = "1 hour" if hours == 1 else f"{hours} hours"
            age, reason = hours * HOUR, f"{merged} and idle for at least {label}"
            too_soon = f"{merged} and requires {label} of inactivity"
        else:
            days = self.config.worktree_days
            label = "1 day" if days == 1 else f"{days} days"
            age, reason = days * DAY, f"unmerged worktree idle for at least {label} with commits retained by Git refs"
            too_soon = f"unmerged worktree requires {label} of inactivity"
        if self.purge:
            return Decision(True, f"{merged or 'worktree commits retained by Git refs'} (retention bypassed by purge)")
        if self.now - checkout.modified < age:
            return Decision(False, too_soon)
        return Decision(True, f"{reason} under disk pressure" if self.pressure and merged else reason)

    def remove_checkout(self, entry: Entry, previous: worktrees.Checkout) -> None:
        _assert_inactive(entry)
        fresh = worktrees.inspect(entry, self.config.rebuildable)
        eligibility = self.checkout_decision(entry, fresh)
        if not eligibility.remove or fresh.record != previous.record or fresh.state != previous.state:
            raise OSError(f"checkout changed after inspection: {eligibility.reason}")
        assert entry.repo is not None
        git_safety.git(entry.repo, "worktree", "remove", "--", str(entry.path), timeout=300)

    def tree(self, entry: Entry, recorded: dict[Path, Entry]) -> list[Result]:
        checkout = None
        reason = self.protection(entry)
        if reason is None:
            try:
                checkout = worktrees.inspect(entry, self.config.rebuildable)
                if entry.repo != checkout.repo:
                    entry = replace(entry, repo=checkout.repo)
                    if self.apply:
                        self.ledger.put(self.db, entry)
                decision = self.checkout_decision(entry, checkout)
                reason = decision.reason
            except OBSERVATION_ERRORS as exc:
                reason = str(exc)
            else:
                if decision.remove and checkout.state is not None:
                    row = self.action(entry, reason, checkout.state,
                                      lambda: self.remove_checkout(entry, checkout), record=checkout.record)
                    if row.action != "error":
                        return [row, *(covered(item, entry.path) for item in recorded.values())]
                    return [row, *self.builds(entry, recorded, None, row.reason)]
        return [self.action(entry, reason), *self.builds(entry, recorded, checkout, reason)]

    def builds(self, parent: Entry, recorded: dict[Path, Entry],
               checkout: worktrees.Checkout | None, parent_reason: str) -> list[Result]:
        paths = set(recorded)
        if checkout:
            paths.update(checkout.outputs)
        rows, covered_paths = [], set()
        for path in sorted(paths):
            existing = recorded.get(path)
            entry = existing or Entry(path, Kind.BUILD, parent.session, "Git-ignored rebuildable folder",
                                      parent.created, 0, 0, 0, worktree=parent.path)
            if cover := next((item for item in path.parents if item in covered_paths), None):
                row = covered(entry, cover)
            elif checkout is None:
                row = self.action(entry, f"containing worktree is protected: {parent_reason}")
            else:
                row = self.build(parent, entry, checkout)
            if row.action in ("remove", "would remove"):
                covered_paths.add(path)
            rows.append(row)
        return rows

    def build(self, parent: Entry, entry: Entry, checkout: worktrees.Checkout) -> Result:
        protection = self.protection(entry)
        if protection:
            return self.action(entry, protection)
        try:
            build = worktrees.build_snapshot(parent, entry.path, self.config.rebuildable)
        except OBSERVATION_ERRORS as exc:
            return self.action(entry, str(exc))
        age = PRESSURE_MIN_AGE if self.pressure else self.config.retain_days * DAY
        label = "one hour under disk pressure" if self.pressure else f"{self.config.retain_days} days"
        if not self.purge and self.now - max(checkout.modified, build.state.modified, entry.last_used) < age:
            return self.action(entry, f"worktree or build output was used or modified within the last {label}")
        reason = parent.with_provenance("Git-ignored rebuildable folder in an inactive worktree")
        return self.action(entry, reason, build.state, lambda: self.remove_build(parent, entry, checkout, build))

    def remove_build(self, parent: Entry, entry: Entry, checkout: worktrees.Checkout, build: worktrees.BuildSnapshot) -> None:
        _assert_inactive(parent)
        if reason := _owner_protection(entry):
            raise OSError(reason)
        record, admin, repo = git_safety.verify_checkout(parent)
        if repo != checkout.repo or record != checkout.record or git_safety.checkout_activity(admin) > checkout.modified:
            raise OSError("containing worktree changed after inspection")
        if worktrees.build_snapshot(parent, entry.path, self.config.rebuildable) != build:
            raise OSError("build output changed after inspection")
        _delete_path(entry.path, build.state, build.ancestors)

    def other(self, entry: Entry) -> Result:
        if entry.kind is Kind.LOG:
            return self.action(entry, "current background log")
        if entry.worktree:
            return self.action(entry, "containing worktree has no verified ownership record")
        if reason := self.protection(entry):
            return self.action(entry, reason)
        try:
            info = safe_stat(entry.path)
            if (info.st_dev, info.st_ino) != (entry.device, entry.inode):
                return self.action(entry, "path identity changed since creation")
            if not self.purge and self.now - max(entry.last_used, info.st_mtime, info.st_ctime) < self.config.retain_days * DAY:
                return self.action(entry, f"used or modified within the last {self.config.retain_days} days")
            state = snapshot(entry.path)
            evidence = Evidence(identity=True, modified_at=state.modified, unchanged=entry.fingerprint == state.fingerprint,
                                lock_abandoned=bool(entry.owner))
            decision = decide(entry, evidence, now=self.now, retain_days=self.config.retain_days,
                              scratch_days=self.config.scratch_days, automatic=self.automatic, purge=self.purge)
        except OBSERVATION_ERRORS as exc:
            return self.action(entry, f"could not verify resource: {exc}")
        if not decision.remove:
            return self.action(entry, decision.reason)

        def remove():
            _assert_inactive(entry)
            if snapshot(entry.path) != state:
                raise OSError("resource changed after inspection")
            _delete_path(entry.path, state)

        return self.action(entry, decision.reason, state, remove)


def covered(entry: Entry, parent: Path) -> Result:
    return Result(str(entry.path), entry.kind.value, f"covered by removal of {parent}", "covered")


def _plan(cleanup: CleanupPass, entries: list[Entry], protected: tuple[Path, ...]) -> list[Result]:
    ledger, db = cleanup.ledger, cleanup.db
    workspaces = ledger.state(db, "workspaces") or {}
    roots: dict[Path, Path | None] = {**worktrees.implicit_roots(entries, [Path.cwd(), *(Path(p) for p in workspaces)])}
    roots.update({canonical(Path(root)): None for root in cleanup.config.worktree_roots})
    adopted = list(worktrees.discover(roots, {item.path for item in entries}, cleanup.now))
    if cleanup.apply:
        for entry in adopted:
            ledger.put(db, entry)
    entries.extend(adopted)

    targets = {entry.worktree or entry.path for entry in entries if entry.kind is not Kind.LOG}
    try:
        cleanup.active.update(Path(path) for path in live_process_pids(targets, command_line=True))
    except OSError as exc:
        cleanup.process_error = f"live processes could not be verified: {exc}"
    cleanup.active.update(path.resolve() for path in protected)

    trees = {entry.path: entry for entry in entries if entry.kind is Kind.WORKTREE}
    artifacts: dict[Path, dict[Path, Entry]] = defaultdict(dict)
    others = []
    for entry in entries:
        if entry.worktree in trees:
            artifacts[entry.worktree][entry.path] = entry
        elif entry.kind is not Kind.WORKTREE:
            others.append(entry)
    rows = [row for tree in trees.values() for row in cleanup.tree(tree, artifacts[tree.path])]
    rows.extend(cleanup.other(item) for item in others)
    return rows


def _drop_missing(db, missing: list[Entry], *, apply: bool) -> list[Result]:
    rows = []
    registrations: dict[Path, set[Path]] = {}
    for entry in missing:
        if not _gone(entry.path):
            rows.append(Result(str(entry.path), entry.kind.value, "path reappeared during cleanup", "keep"))
            continue
        if entry.kind is Kind.WORKTREE:
            try:
                if entry.repo is None:
                    raise git_safety.UnverifiedGit("repository provenance is missing")
                if entry.repo not in registrations:
                    registrations[entry.repo] = git_safety.registered_worktree_paths(entry.repo)
            except OBSERVATION_ERRORS as exc:
                rows.append(Result(str(entry.path), entry.kind.value, f"could not verify Git metadata: {exc}", "keep"))
                continue
            if entry.path in registrations[entry.repo]:
                rows.append(Result(str(entry.path), entry.kind.value, "worktree still has Git metadata", "keep"))
                continue
        rows.append(Result(str(entry.path), entry.kind.value, "settle ledger record because its path is already gone",
                           "drop" if apply else "would drop"))
        if apply:
            db.execute("DELETE FROM resources WHERE path = ?", (str(entry.path),))
    return rows


def run(*, apply: bool = False, automatic: bool = False, purge: bool = False, pressure: bool = False,
        source: str = "manual", ledger: Ledger | None = None, now: float | None = None,
        config: Settings | None = None, protected: tuple[Path, ...] = ()) -> dict:
    from agent.janitor.stale_git import prune_missing

    ledger = ledger or Ledger()
    config = config or settings()
    now = time.time() if now is None else now
    with (ledger.locked() if apply else nullcontext()), ledger.connect(write=apply) as db:
        if apply:
            ledger.settle_interrupted_removals(db)
        entries = ledger.entries(db)
        missing = [entry for entry in entries if _gone(entry.path)]
        missing_paths = {entry.path for entry in missing}
        rows = prune_missing(ledger, db, missing, config, now, apply=apply, purge=purge)
        rows.extend(_drop_missing(db, missing, apply=apply))
        cleanup = CleanupPass(ledger, db, config, now, apply, automatic, purge, pressure, set(), None)
        rows.extend(_plan(cleanup, [entry for entry in entries if entry.path not in missing_paths], protected))
        if apply:
            # Settle only children covered by a confirmed removal. A worktree that
            # independently vanishes will get a metadata-prune attempt on the next pass.
            for row in rows:
                if row.action == "covered" and _gone(Path(row.path)):
                    db.execute("DELETE FROM resources WHERE path = ?", (row.path,))
        result = {
            "at": datetime.fromtimestamp(now, UTC).isoformat(),
            "source": source,
            "bytes_freed": sum(row.bytes for row in rows if row.action == "remove"),
            "removed": sum(row.action == "remove" for row in rows),
            "errors": sum(row.action == "error" for row in rows),
        }
        if apply:
            ledger.set_state(db, "last_run", result)
    return {**result, "items": [asdict(row) for row in rows]}


def status() -> dict:
    from agent.janitor.disk import probe, watched_paths

    ledger = Ledger()
    config = settings()
    with ledger.connect() as db:
        last = ledger.state(db, "last_run")
        state = probe(config, watched_paths(ledger, db, config))
    return {"settings": asdict(config), "last_run": last, "disk": state.result() if state else None}


def summarize(result: dict, on_summary) -> None:
    if on_summary and result["removed"]:
        counts = Counter(item["kind"] for item in result["items"] if item["action"] == "remove")
        kinds = ", ".join(f"{count} {kind}" for kind, count in sorted(counts.items()))
        on_summary(f"Cleanup removed {result['removed']} items ({kinds}) and freed approximately "
                   f"{result['bytes_freed']} bytes.")


def maybe_run_idle(idle_for_seconds: float, on_summary=None) -> None:
    from agent.janitor.disk import Level, observe

    try:
        config = settings()
        state = observe(config=config, on_summary=on_summary)
        if state and on_summary:
            on_summary(state.message)
        if not config.enabled or idle_for_seconds < 1800 or (state and state.level >= Level.ACT):
            return
        ledger = Ledger()
        with ledger.locked(), ledger.connect(write=True) as db:
            schedule = ledger.state(db, "idle") or {}
            now = datetime.now(UTC)
            if not interval_due(schedule, 24, now=now, seed_summary="initial observation",
                                save=lambda value: ledger.set_state(db, "idle", value)):
                return
            db.commit()
            result = run(apply=True, automatic=True, source="idle", ledger=ledger, now=now.timestamp(), config=config)
            ledger.set_state(db, "idle", {"last_run_at": now.isoformat()})
        summarize(result, on_summary)
    except (*OBSERVATION_ERRORS, sqlite3.Error, ConfigBackendUnavailable):
        logger.warning("Cleanup idle pass could not complete", exc_info=True)
