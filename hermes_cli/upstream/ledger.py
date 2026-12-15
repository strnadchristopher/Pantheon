"""Profile-local intake state and the serialized Updates briefing."""

import json
from dataclasses import asdict, dataclass
from datetime import UTC, datetime
from enum import StrEnum
from pathlib import Path
from typing import TypedDict

from utils.files import atomic_json_write


class State(StrEnum):
    NEW = "new"
    RECOMMENDED = "recommended"
    CONSIDER = "consider"
    CONFLICTS = "conflicts"
    TAKEN = "taken"
    ADAPTED = "adapted"
    SKIPPED = "skipped"


PENDING = frozenset({State.RECOMMENDED, State.CONSIDER, State.CONFLICTS})
DECIDED = frozenset({State.TAKEN, State.ADAPTED, State.SKIPPED})


def timestamp() -> str:
    return datetime.now(UTC).isoformat()


@dataclass
class Item:
    group: str
    state: State
    reason: str
    created_at: str
    updated_at: str
    pantheon_commit: str | None = None

    def transition(self, state: State, reason: str, commit: str | None = None) -> None:
        allowed = PENDING if self.state == State.NEW else DECIDED if self.state in PENDING else ()
        if state not in allowed:
            raise ValueError(f"Illegal upstream transition {self.state} → {state}")
        if not reason.strip() or ((state in {State.TAKEN, State.ADAPTED}) != bool(commit)):
            raise ValueError("A reason is required, and take/adapt requires a Pantheon commit")
        self.state = state
        self.reason = reason.strip()
        self.pantheon_commit = commit
        self.updated_at = timestamp()


@dataclass(frozen=True)
class Patch:
    sha: str
    merge: bool


@dataclass
class Group:
    id: str
    title: str
    category: State
    why: str
    files: list[str]
    conflict: bool
    patches: list[Patch]
    base: str


@dataclass
class Evidence:
    """Facts recorded beside a group, kept out of ``Item``/``Group`` so an older reader of the
    same ledger (which builds those from every stored key) still loads it.

    ``conflict_files``: paths the scan's dry cherry-pick against ``base`` left unmerged.
    ``review_branch`` / ``checks``: a take's branch and the focused test commands that passed
    there (a take whose tests fail is refused, so every recorded command passed; ``[]`` means no
    matching suite ran). ``None`` everywhere means not recorded."""

    conflict_files: list[str] | None = None
    review_branch: str | None = None
    checks: list[str] | None = None


class GroupView(TypedDict):
    id: str
    title: str
    category: State
    why: str
    files: list[str]
    conflict: bool
    state: State
    reason: str
    pantheon_commit: str | None
    base: str
    conflict_files: list[str] | None
    review_branch: str | None
    checks: list[str] | None


class Briefing(TypedDict):
    count: int
    scanned_at: str | None
    groups: list[GroupView]
    # The checkout's HEAD when this briefing was read; ``None`` when it could not be read. A group
    # whose ``base`` differs was checked against an older tree.
    head: str | None


class Ledger:
    def __init__(self, path: Path):
        self.path = path
        self.scanned_at: str | None = None
        self.repo: str | None = None
        self.take_branches: dict[str, str] = {}
        self.items: dict[str, Item] = {}
        self.groups: dict[str, Group] = {}
        self.evidence: dict[str, Evidence] = {}
        try:
            data = json.loads(path.read_text(encoding="utf-8-sig"))
        except FileNotFoundError:
            return
        if data["version"] != 1:
            raise ValueError("Unsupported upstream ledger version")
        self.repo = data["repo"]
        self.scanned_at = data["scanned_at"]
        self.take_branches = data.get("take_branches", {})
        for sha, fields in data["items"].items():
            self.items[sha] = Item(**{**fields, "state": State(fields["state"])})
        for group_id, fields in data["groups"].items():
            self.groups[group_id] = Group(**{
                **fields,
                "category": State(fields["category"]),
                "patches": [Patch(**patch) for patch in fields["patches"]],
            })
        known = set(Evidence.__dataclass_fields__)
        for group_id, fields in (data.get("evidence") or {}).items():
            if group_id in self.groups and isinstance(fields, dict):
                self.evidence[group_id] = Evidence(**{k: v for k, v in fields.items() if k in known})

    def add(self, group: Group, conflict_files: list[str] | None = None) -> None:
        if group.id in self.groups or any(patch.sha in self.items for patch in group.patches):
            raise ValueError("Upstream commits already in the ledger")
        for patch in group.patches:
            now = timestamp()
            item = Item(group.id, State.NEW, "", now, now)
            item.transition(group.category, group.why)
            self.items[patch.sha] = item
        self.groups[group.id] = group
        if conflict_files is not None:
            self.evidence[group.id] = Evidence(conflict_files=sorted(conflict_files))

    def record_take(self, group_id: str, branch: str, checks: list[str]) -> None:
        evidence = self.evidence.setdefault(group_id, Evidence())
        evidence.review_branch, evidence.checks = branch, list(checks)

    def snapshot(self, head: str | None = None) -> Briefing:
        groups: list[GroupView] = []
        for group in reversed(list(self.groups.values())):
            item = self.items[group.patches[0].sha]
            evidence = self.evidence.get(group.id, Evidence())
            groups.append({
                "id": group.id, "title": group.title, "category": group.category,
                "why": group.why, "files": group.files, "conflict": group.conflict,
                "state": item.state, "reason": item.reason, "pantheon_commit": item.pantheon_commit,
                "base": group.base, "conflict_files": evidence.conflict_files,
                "review_branch": evidence.review_branch, "checks": evidence.checks,
            })
        return {
            "count": sum(group["state"] in PENDING for group in groups),
            "scanned_at": self.scanned_at,
            "groups": groups,
            "head": head,
        }

    def save(self) -> None:
        atomic_json_write(self.path, {
            "version": 1, "repo": self.repo, "scanned_at": self.scanned_at,
            "take_branches": self.take_branches,
            "items": {sha: asdict(item) for sha, item in self.items.items()},
            "groups": {key: asdict(group) for key, group in self.groups.items()},
            "evidence": {key: asdict(value) for key, value in self.evidence.items()},
        }, mode=0o600, fsync_dir=True)
