"""Plan and execute profile cleanup from fresh on-disk evidence."""

from __future__ import annotations

import logging
import shutil
import sqlite3
import subprocess
import time
from contextlib import nullcontext
from dataclasses import asdict, dataclass, replace
from datetime import UTC, datetime
from pathlib import Path

from agent.idle_schedule import _owner_alive, interval_due
from agent.janitor import git_safety
from agent.janitor.ledger import Ledger, Snapshot, safe_stat, snapshot
from agent.janitor.policy import DAY, Decision, Entry, Evidence, Kind, decide
from hermes_cli.config import load_config_readonly
from hermes_cli.config_backend import ConfigBackendUnavailable
from hermes_cli.worktree_sweep import live_process_pids
from hermes_cli.config_defaults_maintenance import CLEANUP_DEFAULTS

logger = logging.getLogger(__name__)

OBSERVATION_ERRORS = (OSError, RuntimeError, ValueError, subprocess.SubprocessError)


@dataclass(frozen=True)
class Settings:
    enabled: bool
    retain_days: int
    scratch_days: int
    warn_mib: int
    act_mib: int
    critical_mib: int

    @classmethod
    def validate(cls, values: dict) -> Settings:
        defaults = CLEANUP_DEFAULTS
        values = defaults | values
        for name, default in defaults.items():
            if type(values[name]) is not type(default):
                raise ValueError(f"cleanup.{name} must be a {type(default).__name__}")
        if not 1 <= values["retain_days"] <= 3650 or not 1 <= values["scratch_days"] <= 3650:
            raise ValueError("Cleanup retention must be between 1 and 3650 days")
        if not 0 < values["critical_mib"] < values["act_mib"] < values["warn_mib"] <= 2**31:
            raise ValueError("Disk thresholds must satisfy 0 < critical < act < warn, in MiB")
        return cls(**{name: values[name] for name in defaults})


def settings() -> Settings:
    section = load_config_readonly().get("cleanup")
    try:
        return Settings.validate(section if isinstance(section, dict) else {})
    except ValueError:
        return replace(Settings.validate({}), enabled=False)


@dataclass
class Result:
    path: str
    kind: str
    reason: str
    action: str
    bytes: int = 0


def _check(entry: Entry, ledger: Ledger, db, config: Settings, now: float, *,
           automatic: bool, purge: bool, active: set[Path]) -> tuple[Decision, Snapshot | None]:
    try:
        info = safe_stat(entry.path)
        if (info.st_dev, info.st_ino) != (entry.device, entry.inode):
            return Decision(False, "path identity changed since creation"), None
        if entry.kind is Kind.LOG:
            return Decision(False, "current background log"), None
        if entry.kind is Kind.WORKTREE and automatic:
            return Decision(False, "requires a manual cleanup pass"), None
        if any(path == entry.path or path == entry.worktree or path.is_relative_to(entry.path)
               for path in active):
            return Decision(False, "resource is in use by a live process"), None
        if entry.owner and _owner_alive(entry.owner) is not False:
            return Decision(False, "recorded owner is live or cannot be verified"), None
        if not purge and now - max(entry.last_used, info.st_mtime, info.st_ctime) < config.retain_days * DAY:
            return Decision(False, f"used or modified within the last {config.retain_days} days"), None
        state = snapshot(entry.path, linked_worktree=entry.kind is Kind.WORKTREE)
        protection = safe_reason = None
        parent = ledger.get(db, entry.worktree) if entry.worktree else None
        if entry.kind is Kind.WORKTREE or entry.worktree is not None:
            try:
                if entry.kind is Kind.WORKTREE:
                    safe_reason = git_safety.inspect_worktree(entry, remove_checkout=True)
                    if not purge and now - git_safety.checkout_activity(entry.path) < config.retain_days * DAY:
                        protection = "Git checkout was used recently"
                elif parent is None:
                    protection = "containing worktree has no creation record"
                elif not entry.path.is_relative_to(parent.path) or entry.path == parent.path:
                    protection = "artifact is outside its recorded worktree"
                else:
                    parent_stat = safe_stat(parent.path)
                    if (parent_stat.st_dev, parent_stat.st_ino) != (parent.device, parent.inode):
                        protection = "containing worktree identity changed"
                    elif parent.owner and _owner_alive(parent.owner) is not False:
                        protection = "containing worktree is in use"
                    elif not purge and now - max(
                        parent.last_used, parent_stat.st_ctime, git_safety.checkout_activity(parent.path),
                    ) < config.retain_days * DAY:
                        protection = "containing worktree was used recently"
                    else:
                        git_safety.inspect_worktree(parent, remove_checkout=False)
                        relative = str(entry.path.relative_to(parent.path))
                        ignored = git_safety.git(parent.path, "check-ignore", "-q", "--", relative, optional=True)
                        tracked = git_safety.output(parent.path, "ls-files", "--", relative)
                        if ignored.returncode != 0 or tracked:
                            protection = "artifact overlaps tracked or non-ignored files"
            except git_safety.UnverifiedGit as exc:
                protection = str(exc)
        evidence = Evidence(
            identity=True, modified_at=state.modified,
            unchanged=entry.fingerprint == state.fingerprint,
            git_protection=protection, lock_abandoned=bool(entry.owner), safe_reason=safe_reason,
        )
        return decide(entry, evidence, now=now, retain_days=config.retain_days,
                      scratch_days=config.scratch_days, automatic=automatic, purge=purge), state
    except OBSERVATION_ERRORS as exc:
        return Decision(False, f"could not verify resource: {exc}"), None


def _remove(entry: Entry, state: Snapshot) -> None:
    if live_process_pids([entry.worktree or entry.path]):
        raise OSError("resource is in use by a live process")
    if snapshot(entry.path, linked_worktree=entry.kind is Kind.WORKTREE) != state:
        raise OSError("resource changed after inspection")
    if entry.kind is Kind.WORKTREE:
        assert entry.repo is not None
        git_safety.git(entry.repo, "worktree", "remove", str(entry.path))
    elif entry.path.is_dir():
        if not shutil.rmtree.avoids_symlink_attacks:
            raise OSError("safe recursive removal is unavailable on this platform")
        shutil.rmtree(entry.path)
    else:
        entry.path.unlink()


def _prune_missing(ledger: Ledger, db, entries: list[Entry], config: Settings, now: float,
                   *, apply: bool, purge: bool) -> list[Result]:
    from agent.janitor.stale_git import prune_missing

    return prune_missing(ledger, db, entries, config, now, apply=apply, purge=purge)


def run(*, apply: bool = False, automatic: bool = False, purge: bool = False,
        source: str = "manual", ledger: Ledger | None = None, now: float | None = None,
        config: Settings | None = None) -> dict:
    ledger = ledger or Ledger()
    config = config or settings()
    now = time.time() if now is None else now
    rows = []
    with (ledger.locked() if apply else nullcontext()), ledger.connect(write=apply) as db:
        if apply:
            ledger.settle_interrupted_removals(db)
        entries = ledger.entries(db)
        active = {Path(path) for path in live_process_pids(
            {entry.worktree or entry.path for entry in entries
             if entry.kind is not Kind.LOG and (purge or now - entry.last_used >= config.retain_days * DAY)}
        )}
        # Inspect a checkout before its artifacts so an apply cannot remove a
        # checkout that its corresponding preview would keep.
        for entry in sorted(entries, key=lambda item: item.kind is not Kind.WORKTREE):
            decision, state = _check(entry, ledger, db, config, now, automatic=automatic, purge=purge, active=active)
            row = Result(str(entry.path), entry.kind.value, decision.reason, "keep")
            if decision.remove and state is not None:
                row.action = "remove" if apply else "would remove"
                row.bytes = state.bytes
                if apply:
                    audit_id = ledger.begin_removal(db, now, row.kind, row.path, entry.session,
                                                    row.reason, row.bytes)
                    try:
                        _remove(entry, state)
                    except OBSERVATION_ERRORS as exc:
                        ledger.finish_removal(db, audit_id, "error", reason=str(exc))
                        row.action, row.reason, row.bytes = "error", str(exc), 0
                    else:
                        ledger.finish_removal(db, audit_id, "removed", resource=row.path)
            rows.append(row)
        if not automatic:
            rows.extend(_prune_missing(ledger, db, entries, config, now, apply=apply, purge=purge))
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
        state = probe(config, watched_paths(ledger, db))
    return {"settings": asdict(config), "last_run": last, "disk": state.result() if state else None}


def maybe_run_idle(idle_for_seconds: float, on_summary=None) -> None:
    from agent.janitor.disk import observe

    try:
        config = settings()
        state = observe(config=config)
        if state and on_summary:
            on_summary(state.message)
        if not config.enabled or idle_for_seconds < 1800:
            return
        ledger = Ledger()
        with ledger.locked(), ledger.connect(write=True) as db:
            schedule = ledger.state(db, "idle") or {}
            now = datetime.now(UTC)
            if not interval_due(schedule, 24, now=now, seed_summary="initial observation",
                                save=lambda value: ledger.set_state(db, "idle", value)):
                return
            ledger.set_state(db, "idle", {"last_run_at": now.isoformat()})
            db.commit()
            result = run(apply=True, automatic=True, source="idle", ledger=ledger, now=now.timestamp(), config=config)
        if result["removed"] and on_summary:
            on_summary(f"Cleanup removed {result['removed']} items and freed {result['bytes_freed']} bytes.")
    except (*OBSERVATION_ERRORS, sqlite3.Error, ConfigBackendUnavailable):
        logger.warning("Cleanup idle pass could not complete", exc_info=True)
