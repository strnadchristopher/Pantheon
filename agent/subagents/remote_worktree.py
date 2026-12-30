"""A placed subagent's worktree on its machine: this repository's commit goes out, its work comes home as a branch.

Git runs over this host's own SSH login to the machine, so no credential is needed there. The machine keeps one bare
copy per repository, which makes every later subagent's checkout a small push. The branch has the name local
isolation gives it (``hermes-subagent/subagent-<id>``), and nothing on the machine is removed until this host holds
the same commit.
"""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
from pathlib import Path
import shlex

from agent.subagents.worktree import _run_git, resolve_repo_root

_ROOT = ".pantheon-fleet"  # in the machine's home directory
_PUSH_TIMEOUT_S = 900  # a repository's first push carries its whole history
_GIT_TIMEOUT_S = 120


class RemoteWorktreeError(RuntimeError):
    """The worktree could not be prepared, or its work could not be brought home."""


@dataclass(frozen=True)
class Snapshot:
    """The tree at one moment, held on this host. *dirty*: its top commit is work the subagent had not committed."""

    commit: str
    dirty: bool


@dataclass(frozen=True)
class RemoteWorktree:
    repo_root: str
    ssh: str
    name: str
    base: str

    @property
    def branch(self) -> str:
        return f"hermes-subagent/{self.name}"

    @property
    def snapshot_ref(self) -> str:
        return f"refs/fleet/{self.name}-wip"

    @property
    def store(self) -> str:
        """The bare copy, relative to the machine's home. Named by path: two checkouts of one name stay apart."""
        digest = hashlib.sha256(self.repo_root.encode()).hexdigest()[:8]
        return f"{_ROOT}/repos/{Path(self.repo_root).name}-{digest}.git"

    @property
    def path(self) -> str:
        return f"{_ROOT}/work/{self.name}"

    @property
    def url(self) -> str:
        return f"{self.ssh}:{self.store}"


def plan(parent_cwd: str | None, ssh: str, subagent_id: str) -> RemoteWorktree | None:
    """The worktree a subagent of *parent_cwd* gets, off the parent's ``HEAD``; None outside a git repository."""
    root = resolve_repo_root(parent_cwd)
    if root is None:
        return None
    head = _run_git(["rev-parse", "--verify", "HEAD^{commit}"], cwd=root)
    if head.returncode != 0:
        return None  # no commit yet: nothing to branch from
    return RemoteWorktree(root, ssh, f"subagent-{subagent_id.replace('/', '-')}", head.stdout.strip())


def _git(tree: RemoteWorktree, *args: str, timeout: int = _GIT_TIMEOUT_S) -> str:
    done = _run_git(list(args), cwd=tree.repo_root, timeout=timeout)
    if done.returncode != 0:
        raise RemoteWorktreeError(f"git {args[0]} failed: {done.stderr.strip()[-400:]}")
    return done.stdout


def _script(*lines: str) -> str:
    return "\n".join(("set -e", "export GIT_TERMINAL_PROMPT=0", 'cd "$HOME"', *lines))


def prepare(tree: RemoteWorktree, run, *, start: Snapshot | None = None) -> str:
    """Create the worktree; returns its absolute path. *run(script)* runs bash on the machine and returns its output.

    *start* is a snapshot to go on from, when the subagent has already worked on a machine that died.
    """
    q = shlex.quote
    run(_script(f"mkdir -p {_ROOT}/repos {_ROOT}/work", f"[ -d {q(tree.store)} ] || git init -q --bare {q(tree.store)}"))
    commit = start.commit if start else tree.base
    _git(tree, "push", "--quiet", "--no-verify", "--force", tree.url, f"{commit}:refs/fleet/{tree.name}",
         timeout=_PUSH_TIMEOUT_S)
    made = run(_script(
        f"git -C {q(tree.store)} -c core.hooksPath=/dev/null worktree add -q -B {q(tree.branch)}"
        f" \"$HOME\"/{q(tree.path)} {commit}",
        # A snapshot holds uncommitted work: give it back as that, on top of the last real commit.
        *([f"git -C {q(tree.path)} reset -q --mixed {commit}^"] if start and start.dirty else []),
        f"cd {q(tree.path)}", "pwd -P"))
    return made.strip().splitlines()[-1]


def snapshot(tree: RemoteWorktree, run) -> Snapshot:
    """Bring the tree as it is now home, commits and uncommitted files, without touching the subagent's index or
    branch."""
    q = shlex.quote
    said = run(_script(
        f"cd {q(tree.path)}", 'index="$(git rev-parse --absolute-git-dir)/fleet-index"',
        'cp "$(git rev-parse --absolute-git-dir)/index" "$index"', 'export GIT_INDEX_FILE="$index"',
        "git add -A", "tree=$(git write-tree)", 'rm -f "$index"',
        "commit=$(git rev-parse HEAD) state=clean", 'if [ "$tree" != "$(git rev-parse HEAD^{tree})" ]; then',
        "commit=$(git -c user.name=Pantheon -c user.email=fleet@localhost commit-tree \"$tree\" -p HEAD"
        " -m 'Uncommitted work') state=dirty", "fi",
        f"git update-ref {q(tree.snapshot_ref)} \"$commit\"", 'echo "$commit $state"')).split()
    return Snapshot(_fetch(tree, tree.snapshot_ref, tree.snapshot_ref, said[-2]), said[-1] == "dirty")


def _fetch(tree: RemoteWorktree, theirs: str, ours: str, commit: str) -> str:
    _git(tree, "fetch", "--quiet", "--no-tags", "--no-write-fetch-head", tree.url, f"+{theirs}:{ours}",
         timeout=_PUSH_TIMEOUT_S)
    here = _git(tree, "rev-parse", ours).strip()
    if here != commit:
        raise RemoteWorktreeError(f"{ours} arrived as {here[:12]}, but the machine has {commit[:12]}")
    return here


def last_home(tree: RemoteWorktree) -> Snapshot | None:
    """What an earlier run of this subagent brought to this host, uncommitted work first."""
    for ref, dirty in ((tree.snapshot_ref, True), (f"refs/heads/{tree.branch}", False)):
        found = _run_git(["rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}"], cwd=tree.repo_root)
        if found.returncode == 0:
            return Snapshot(found.stdout.strip(), dirty)
    return None


def bring_home(tree: RemoteWorktree, run) -> dict:
    """End of the subagent: its branch, and a snapshot of what it left uncommitted, are here before anything there is
    removed. Returns what the asking agent is told."""
    q = shlex.quote
    left = snapshot(tree, run)
    head = run(_script(f"git -C {q(tree.path)} rev-parse {q('refs/heads/' + tree.branch)}")).split()[-1]
    result: dict = {"branch": None, "commit": None, "uncommitted": tree.snapshot_ref if left.dirty else None}
    if not left.dirty:  # the branch says it all
        _git(tree, "update-ref", "-d", tree.snapshot_ref)
    if head != tree.base:
        result.update(branch=tree.branch, commit=_fetch(tree, f"refs/heads/{tree.branch}", f"refs/heads/{tree.branch}", head))
    remove(tree, run)
    return result


def remove(tree: RemoteWorktree, run) -> None:
    q = shlex.quote
    run(_script(
        f"git -C {q(tree.store)} worktree remove --force \"$HOME\"/{q(tree.path)}",
        f"git -C {q(tree.store)} update-ref -d {q('refs/heads/' + tree.branch)}",
        f"git -C {q(tree.store)} update-ref -d {q('refs/fleet/' + tree.name)}",
        f"git -C {q(tree.store)} update-ref -d {q(tree.snapshot_ref)}"))
