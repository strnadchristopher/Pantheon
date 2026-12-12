"""Paths Pantheon removed from upstream on purpose, kept out of every upstream intake.

``pm/pantheon-removed-paths.txt`` lists them: one git-relative path per line, a trailing ``/``
for a whole directory, ``!path`` for an exact exception inside it, and ``#`` comments.
A line ``old -> new`` records a file Pantheon kept under a
new path (the GPUI client's fonts and images that used to live in the Electron app): upstream
edits to ``old`` are applied to ``new`` instead of being dropped.

Upstream keeps editing the removed Electron client every day. A cherry-pick that touches it would
otherwise stop on a modify/delete conflict, and a commit that adds a new file under a removed
directory would bring that file back without any conflict at all. :func:`keep_out` settles both
after each pick: removed paths leave the index and the work tree, moved paths take upstream's
content at their new home, and every other path is left exactly as git produced it.
"""

from __future__ import annotations

import subprocess
from dataclasses import dataclass, field
from pathlib import Path

REMOVED_PATHS = "pm/pantheon-removed-paths.txt"
#: Git options for every intake cherry-pick. Pantheon moved a few files out of removed directories
#: (``old -> new`` lines); git's directory-rename detection would infer that the whole directory moved
#: and put new upstream files for the removed client inside the kept one.
PICK_OPTIONS = ("-c", "merge.directoryRenames=false")
_IDENTITY = ("-c", "user.name=Hermes Upstream", "-c", "user.email=upstream@local")


@dataclass(frozen=True)
class RemovedPaths:
    prefixes: tuple[str, ...] = ()
    files: frozenset[str] = frozenset()
    moved: dict[str, str] = field(default_factory=dict)
    kept: frozenset[str] = frozenset()

    @classmethod
    def load(cls, tree: Path) -> RemovedPaths:
        path = Path(tree) / REMOVED_PATHS
        if not path.is_file():
            return cls()
        prefixes: list[str] = []
        files: set[str] = set()
        moved: dict[str, str] = {}
        kept: set[str] = set()
        for raw in path.read_text(encoding="utf-8-sig").splitlines():
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            if line.startswith("!"):
                kept.add(line[1:])
                continue
            old, arrow, new = (part.strip() for part in line.partition("->"))
            if arrow:
                moved[old] = new
                files.add(old)
            elif old.endswith("/"):
                prefixes.append(old)
            else:
                files.add(old)
        return cls(tuple(prefixes), frozenset(files), moved, frozenset(kept))

    def __bool__(self) -> bool:
        return bool(self.prefixes or self.files)

    def matches(self, path: str) -> bool:
        return path in self.files or (path.startswith(self.prefixes) and path not in self.kept)


def _git(path: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    from hermes_cli.upstream.intake import git

    return git(path, *args, check=check)


def _unmerged(path: Path) -> dict[str, set[str]]:
    """Unmerged path -> the stages present (``1`` base, ``2`` ours, ``3`` theirs)."""
    stages: dict[str, set[str]] = {}
    for entry in _git(path, "ls-files", "-u", "-z").stdout.split("\0"):
        if "\t" in entry:
            meta, name = entry.split("\t", 1)
            stages.setdefault(name, set()).add(meta.split()[2])
    return stages


def _carry(path: Path, removed: RemovedPaths, name: str, spec: str) -> None:
    """Write the blob ``spec`` to the new home of the moved file ``name`` and stage it."""
    target = removed.moved.get(name)
    if target is None:
        return
    data = subprocess.run(["git", "-C", str(path), "cat-file", "blob", spec], capture_output=True,
                          check=True, timeout=120).stdout
    (path / target).parent.mkdir(parents=True, exist_ok=True)
    (path / target).write_bytes(data)
    _git(path, "add", "--", target)


def _drop(path: Path, names: list[str]) -> None:
    _git(path, "rm", "-q", "-r", "-f", "--ignore-unmatch", "--", *names)


def _settle_index(path: Path, removed: RemovedPaths) -> list[str]:
    """Resolve unmerged removed paths and unstage removed paths git added; returns what it removed."""
    settled: list[str] = []
    for name, stages in _unmerged(path).items():
        if not removed.matches(name):
            continue
        if "3" in stages:  # upstream's side of a moved file lands at its new home
            _carry(path, removed, name, f":3:{name}")
        settled.append(name)
    if settled:
        _drop(path, settled)
    staged = [name for name in _git(path, "diff", "--cached", "--name-only", "--no-renames", "-z", "HEAD")
              .stdout.split("\0") if name and removed.matches(name)]
    for name in staged:
        if (path / name).is_file():
            _carry(path, removed, name, f":0:{name}")
    if staged:
        _drop(path, staged)
    return settled + staged


def keep_out(path: Path, result: subprocess.CompletedProcess[str], *, dry: bool,
             parent: str | None = None) -> subprocess.CompletedProcess[str]:
    """Keep removed paths out of the cherry-pick that produced ``result`` in ``path``.

    ``dry`` picks (``--no-commit``) and stopped picks are settled in the index. A stopped pick whose
    only conflicts were removed paths is committed with its prepared message (``-x`` provenance
    included) and reported as a success. A committed pick that added removed paths has them taken
    out of its commit. Conflicts on any other path are left for the caller, unchanged.
    """
    removed = RemovedPaths.load(path)
    if not removed:
        return result
    stopped = _git(path, "rev-parse", "--verify", "-q", "CHERRY_PICK_HEAD", check=False).returncode == 0
    if dry or stopped:
        _settle_index(path, removed)
        if result.returncode and not _unmerged(path):
            if stopped and not dry:
                _git(path, *_IDENTITY, "commit", "--allow-empty", "--no-edit", "--no-verify")
            return subprocess.CompletedProcess(result.args, 0, result.stdout, result.stderr)
        return result
    if result.returncode:
        return result
    base = parent or "HEAD^1"
    added = [name for name in _git(path, "diff", "--name-only", "--no-renames", "-z", base, "HEAD")
             .stdout.split("\0") if name and removed.matches(name)]
    if added:
        for name in added:
            if (path / name).is_file():
                _carry(path, removed, name, f"HEAD:{name}")
        _drop(path, added)
        _git(path, *_IDENTITY, "commit", "--amend", "--allow-empty", "--no-edit", "--no-verify")
    return result


def only_removed(files: list[str], removed: RemovedPaths) -> bool:
    """Whether every path an upstream group touches is one Pantheon removed (moves excluded)."""
    return bool(files) and all(removed.matches(name) and name not in removed.moved for name in files)
