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


class Briefing(TypedDict):
    count: int
    scanned_at: str | None
    groups: list[GroupView]


class Ledger:
    def __init__(self, path: Path):
        self.path = path
        self.scanned_at: str | None = None
        self.repo: str | None = None
        self.take_branches: dict[str, str] = {}
        self.items: dict[str, Item] = {}
        self.groups: dict[str, Group] = {}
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

    def add(self, group: Group) -> None:
        if group.id in self.groups or any(patch.sha in self.items for patch in group.patches):
            raise ValueError("Upstream commits already in the ledger")
        for patch in group.patches:
            now = timestamp()
            item = Item(group.id, State.NEW, "", now, now)
            item.transition(group.category, group.why)
            self.items[patch.sha] = item
        self.groups[group.id] = group

    def snapshot(self) -> Briefing:
        groups: list[GroupView] = []
        for group in reversed(list(self.groups.values())):
            item = self.items[group.patches[0].sha]
            groups.append({
                "id": group.id, "title": group.title, "category": group.category,
                "why": group.why, "files": group.files, "conflict": group.conflict,
                "state": item.state, "reason": item.reason, "pantheon_commit": item.pantheon_commit,
            })
        return {
            "count": sum(group["state"] in PENDING for group in groups),
            "scanned_at": self.scanned_at,
            "groups": groups,
        }

    def save(self) -> None:
        atomic_json_write(self.path, {
            "version": 1, "repo": self.repo, "scanned_at": self.scanned_at,
            "take_branches": self.take_branches,
            "items": {sha: asdict(item) for sha, item in self.items.items()},
            "groups": {key: asdict(group) for key, group in self.groups.items()},
        }, mode=0o600, fsync_dir=True)
