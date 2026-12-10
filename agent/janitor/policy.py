"""Pure retention policy. The probes supplying evidence fail closed."""

from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path

DAY = 86400


class Kind(StrEnum):
    WORKTREE = "worktree"
    BUILD = "build"
    CACHE = "cache"
    SCRATCH = "scratch"
    LOG = "background log"
    ROTATED_LOG = "rotated log"
    LOCK = "lock"


@dataclass(frozen=True)
class Entry:
    path: Path
    kind: Kind
    session: str
    purpose: str
    created: float
    last_used: float
    device: int
    inode: int
    repo: Path | None = None
    branch: str | None = None
    worktree: Path | None = None
    fingerprint: str | None = None
    owner: dict | None = None
    adopted_root: Path | None = None

    def with_provenance(self, reason: str) -> str:
        if self.adopted_root is not None:
            return f"{reason} (located beneath agent worktree root {self.adopted_root})"
        return reason


@dataclass(frozen=True)
class Decision:
    remove: bool
    reason: str


@dataclass(frozen=True)
class Evidence:
    identity: bool = False
    modified_at: float = 0
    unchanged: bool = False
    active: bool = False
    git_protection: str | None = None
    lock_abandoned: bool = False
    safe_reason: str | None = None


def decide(
    entry: Entry, evidence: Evidence, *, now: float, retain_days: int, scratch_days: int,
    automatic: bool = False, purge: bool = False,
) -> Decision:
    if not evidence.identity:
        return Decision(False, "recorded path is missing, replaced, or unsafe")
    if evidence.active:
        return Decision(False, "resource is in use")
    if evidence.git_protection:
        return Decision(False, evidence.git_protection)
    if entry.kind is Kind.LOG:
        return Decision(False, "current background log")
    if automatic and entry.kind is Kind.LOCK:
        return Decision(False, "requires a manual cleanup pass")
    if entry.kind is Kind.WORKTREE and not evidence.safe_reason:
        return Decision(False, "worktree safety could not be verified")
    if entry.kind is Kind.LOCK and not evidence.lock_abandoned:
        return Decision(False, "lock owner is live or cannot be verified")
    if entry.kind is not Kind.WORKTREE and not evidence.unchanged:
        return Decision(False, "contents changed or ownership could not be established")
    days = max(retain_days, scratch_days) if entry.kind is Kind.SCRATCH else retain_days
    if not purge and now - max(entry.created, entry.last_used, evidence.modified_at) < days * DAY:
        return Decision(False, f"used or modified within the last {days} days")
    return Decision(True, evidence.safe_reason or {
        Kind.BUILD: "unchanged recorded agent build output",
        Kind.CACHE: "unchanged agent cache",
        Kind.SCRATCH: "agent scratch past its retention period",
        Kind.ROTATED_LOG: "rotated agent log past its retention period",
        Kind.LOCK: "recorded lock owner has exited",
    }[entry.kind])
