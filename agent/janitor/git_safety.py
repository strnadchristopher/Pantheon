"""Git evidence for the janitor. Never use force or delete a ref."""

from __future__ import annotations

import json
import os
import re
import stat
import subprocess
from pathlib import Path
from urllib.parse import urlparse

from agent.janitor.ledger import safe_stat
from agent.janitor.policy import Entry
from hermes_cli._subprocess_compat import harden_git_argv, noninteractive_repo_git_env
from hermes_cli.github_cli_env import github_cli_env
from hermes_cli.worktree_retention import private_worktree_refs
from hermes_constants import get_hermes_home
from utils.git import run_git


class UnverifiedGit(RuntimeError):
    pass


def _git_environment(path: Path) -> dict[str, str]:
    env = noninteractive_repo_git_env(path)
    if env is None:
        raise UnverifiedGit("repository configuration could not be verified")
    env.update(LC_ALL="C", GIT_NO_LAZY_FETCH="1", GIT_OPTIONAL_LOCKS="0", GIT_NO_REPLACE_OBJECTS="1")
    return env


def git(path: Path, *args: str, optional: bool = False, timeout: float = 8):
    env = _git_environment(path)
    result = run_git(harden_git_argv(args), cwd=path, env=env, timeout=timeout)
    if result.returncode != 0 and not optional:
        raise UnverifiedGit(result.stderr.strip() or "Git could not verify the checkout")
    return result


def output(path: Path, *args: str) -> str:
    return git(path, *args).stdout.strip()


def worktrees(repo: Path) -> list[dict[str, str]]:
    trees = []
    for field in git(repo, "worktree", "list", "--porcelain", "-z").stdout.split("\0"):
        name, _, value = field.partition(" ")
        if name == "worktree":
            trees.append({})
        if name and trees:
            trees[-1][name] = value
    return trees


def common_dir(repo: Path) -> Path:
    return Path(output(repo, "rev-parse", "--path-format=absolute", "--git-common-dir"))


def _pointer(path: Path, prefix: str = "") -> Path:
    info = safe_stat(path)
    if not stat.S_ISREG(info.st_mode) or info.st_size > 4096:
        raise UnverifiedGit("Git worktree pointer is not a small regular file")
    value = os.fsdecode(path.read_bytes()).removesuffix("\n").removesuffix("\r")
    if not value.startswith(prefix) or len(value) == len(prefix) or "\x00" in value:
        raise UnverifiedGit("Git worktree pointer is malformed")
    return Path(os.path.abspath(path.parent / value.removeprefix(prefix)))


def linked_admin(path: Path) -> Path:
    admin = _pointer(path / ".git", "gitdir: ")
    if (admin.parent.name != "worktrees" or not stat.S_ISDIR(safe_stat(admin).st_mode)
            or admin_worktree(admin) != path):
        raise UnverifiedGit("checkout does not have reciprocal linked worktree metadata")
    return admin


def admin_worktree(admin: Path) -> Path:
    pointer = _pointer(admin / "gitdir")
    if pointer.name != ".git":
        raise UnverifiedGit("worktree metadata does not point to a checkout")
    return pointer.parent


def registered_worktree_paths(repo: Path) -> set[Path]:
    paths = {Path(record["worktree"]) for record in worktrees(repo)}
    if repo not in paths:
        raise UnverifiedGit("recorded repository no longer matches Git's worktree list")
    root = common_dir(repo) / "worktrees"
    try:
        if not stat.S_ISDIR(safe_stat(root).st_mode):
            raise UnverifiedGit("worktree metadata directory is unsafe")
    except FileNotFoundError:
        if not os.path.lexists(root):
            return paths
        raise
    # Git can omit admin directories whose gitdir pointer was lost or damaged.
    # Keep ownership when any such directory could still belong to a missing checkout.
    for admin in root.iterdir():
        if admin.is_dir() or admin.is_symlink():
            paths.add(admin_worktree(admin))
    return paths


def linked_record(records: list[dict[str, str]], path: Path) -> dict[str, str]:
    for record in records[1:]:
        if record["worktree"] == str(path):
            if not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", record.get("HEAD", "")):
                raise UnverifiedGit("linked worktree has no verified HEAD")
            return record
    raise UnverifiedGit("path is not a registered linked worktree")


def worktree_record(entry: Entry) -> dict[str, str]:
    if entry.repo is None:
        raise UnverifiedGit("repository provenance is missing")
    return linked_record(worktrees(entry.repo), entry.path)


def branch_name(record: dict[str, str]) -> str | None:
    ref = record.get("branch")
    if ref and ref.startswith("refs/heads/"):
        return ref.removeprefix("refs/heads/")
    if "detached" in record and ref is None:
        return None
    raise UnverifiedGit("checkout branch could not be verified")


def status(path: Path, *paths: Path, ignored: bool = False) -> str:
    args = ["--literal-pathspecs", "-c", "core.fsmonitor=false", "-c", "core.trustctime=true", "-c", "core.checkStat=default",
            "--no-optional-locks", "status", "--porcelain=v1", "-z", "--untracked-files=all",
            "--ignore-submodules=none", "--no-renames"]
    if ignored:
        args.append("--ignored=matching")
    if paths:
        args.extend(("--", *(item.as_posix() for item in paths)))
    return git(path, *args, timeout=120).stdout


def _github_repository(url: str, repo: Path) -> str | None:
    if url.startswith("git@github.com:"):
        url = url.replace("git@github.com:", "https://github.com/", 1)
    parsed = urlparse(url)
    if (parsed.scheme in ("https", "ssh") and parsed.hostname == "github.com"
            and re.fullmatch(r"/[\w.-]+/[\w.-]+", parsed.path)):
        return parsed.path.removeprefix("/").removesuffix(".git")
    local = Path(parsed.path if parsed.scheme == "file" else url)
    if parsed.scheme in ("", "file") and not parsed.netloc and (repo / local).is_dir():
        return None
    raise UnverifiedGit("open pull requests could not be verified for a remote")


def _github_query(repo: Path, args: list[str]):
    env = github_cli_env(get_hermes_home())
    env["GH_PROMPT_DISABLED"] = "1"
    reply = subprocess.run(
        ["gh", *args], cwd=repo, env=env,
        capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=8, check=False,
    )
    if reply.returncode:
        raise UnverifiedGit("open pull requests could not be verified")
    return json.loads(reply.stdout)


def _is_open_on_github(repo: Path, project: str, branch: str) -> bool:
    # A fork's pull request is listed in the base repository. Checking only
    # origin would miss that PR on checkouts whose upstream isn't configured.
    source = _github_query(repo, ["api", f"repos/{project}", "--hostname", "github.com"])
    if not isinstance(source, dict) or type(source.get("fork")) is not bool:
        raise UnverifiedGit("GitHub fork status could not be verified")
    projects = [project]
    if source["fork"]:
        metadata = source.get("parent")
        parent = metadata.get("full_name") if isinstance(metadata, dict) else None
        if not isinstance(parent, str) or not re.fullmatch(r"[\w.-]+/[\w.-]+", parent):
            raise UnverifiedGit("GitHub fork parent could not be verified")
        projects.append(parent)
    for name in projects:
        result = _github_query(repo, [
            "pr", "list", "--repo", f"github.com/{name}", "--state", "open",
            "--head", branch, "--limit", "1", "--json", "number",
        ])
        if not isinstance(result, list):
            raise UnverifiedGit("open pull requests could not be verified")
        if result:
            return True
    return False


def open_pull_request(repo: Path, branch: str) -> bool:
    projects = set()
    for remote in output(repo, "remote").splitlines():
        urls = output(repo, "remote", "get-url", "--all", remote).splitlines()
        push_urls = output(repo, "remote", "get-url", "--all", "--push", remote).splitlines()
        for url in set(urls + push_urls):
            if project := _github_repository(url, repo):
                projects.add(project)
    return any(_is_open_on_github(repo, project, branch) for project in sorted(projects))


def _ancestor(repo: Path, head: str, tip: str) -> bool:
    result = git(repo, "merge-base", "--is-ancestor", head, tip, optional=True)
    if result.returncode not in (0, 1):
        raise UnverifiedGit("merge ancestry could not be verified")
    return result.returncode == 0


def merge_reason(repo: Path, head: str, *, local: bool = True) -> str | None:
    refs = output(repo, "for-each-ref", "--format=%(objectname) %(refname) %(symref)",
                  "refs/heads", "refs/remotes")
    branches, remote_refs, remote_defaults = {}, {}, {}
    remotes = set(output(repo, "remote").splitlines())
    for line in refs.splitlines():
        commit, ref, *symbolic = line.split()
        if ref.startswith("refs/heads/"):
            branches[ref.removeprefix("refs/heads/")] = commit
            continue
        if symbolic:
            if ref.endswith("/HEAD") and ref.removeprefix("refs/remotes/").removesuffix("/HEAD") in remotes:
                remote_defaults[ref] = commit, symbolic[0].removeprefix(ref.removesuffix("/HEAD") + "/")
        elif any(ref.startswith(f"refs/remotes/{remote}/") for remote in remotes):
            remote_refs[ref] = commit

    if head in remote_refs.values():
        return "clean worktree identical to a pushed ref (local remote-tracking ref)"
    for remote in sorted(remotes):
        # Remote HEAD is authoritative when present. Without it, use the conventional default.
        prefix = f"refs/remotes/{remote}/"
        tip, _ = remote_defaults.get(prefix + "HEAD", (None, None))
        tip = tip or remote_refs.get(prefix + "main") or remote_refs.get(prefix + "master")
        if tip and _ancestor(repo, head, tip):
            return "clean worktree merged into a remote default branch"
    if local:
        configured = git(repo, "config", "--get", "init.defaultBranch", optional=True)
        if configured.returncode not in (0, 1):
            raise UnverifiedGit("local default branch could not be verified")
        names = (configured.stdout.strip(), *(name for _, name in remote_defaults.values()), "main", "master")
        trunk = next((branches[name] for name in names if name in branches), None)
        if trunk and _ancestor(repo, head, trunk):
            return "clean worktree merged into the local default branch"
    return None


def protect_reachability(entry: Entry, record: dict[str, str]) -> None:
    assert entry.repo is not None
    branch, head = branch_name(record), record["HEAD"]
    if branch is None:
        durable = output(entry.repo, "for-each-ref", f"--contains={head}", "--count=1",
                         "--format=%(refname)", "refs/heads", "refs/tags", "refs/remotes")
        if not durable:
            raise UnverifiedGit("detached HEAD is not reachable from a branch, tag, or remote ref")
    elif output(entry.repo, "rev-parse", "--verify", f"refs/heads/{branch}^{{commit}}") != head:
        raise UnverifiedGit("checkout HEAD is no longer held by its branch")

    # refs/stash, its reflog and all stash objects belong to the common Git directory.
    # Removing a linked checkout leaves them intact. They are not used to prove HEAD reachability.
    if private_worktree_refs(entry.path, _git_environment(entry.path)):
        raise UnverifiedGit("per-worktree refs contain otherwise unreferenced commits")
    protect_reflog(entry.path)


_OPERATION_MARKERS = (
    "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "REBASE_HEAD", "BISECT_START", "BISECT_LOG",
    "rebase-apply", "rebase-merge", "sequencer", "index.lock",
)


def operation_in_progress(admin: Path) -> bool:
    for marker in _OPERATION_MARKERS:
        try:
            (admin / marker).lstat()
        except FileNotFoundError:
            continue
        return True
    return False


def verify_checkout(entry: Entry) -> tuple[dict[str, str], Path, Path]:
    info = safe_stat(entry.path)
    if (info.st_dev, info.st_ino) != (entry.device, entry.inode):
        raise UnverifiedGit("path identity changed since creation or adoption")
    admin = linked_admin(entry.path)
    if entry.repo is None or admin.parent.parent != common_dir(entry.repo):
        raise UnverifiedGit("checkout Git directory does not belong to the recorded repository")
    layout = output(entry.path, "rev-parse", "--show-toplevel", "--absolute-git-dir")
    if layout != f"{entry.path}\n{admin}":
        raise UnverifiedGit("Git does not use the expected checkout and administrative directory")
    records = worktrees(entry.repo)
    record = linked_record(records, entry.path)
    # A producer can have run worktree add from another linked checkout.
    # Retain the main or bare repository in the audit so it outlives either lane.
    repo = Path(records[0]["worktree"])
    if "locked" in record or "prunable" in record:
        raise UnverifiedGit("Git worktree is locked or marked prunable")
    if operation_in_progress(admin):
        raise UnverifiedGit("Git operation in progress")
    return record, admin, repo


def checkout_activity(admin: Path) -> float:
    locations = (admin / "HEAD", admin / "logs/HEAD", admin / "index")
    touched = []
    for location in locations:
        try:
            info = location.lstat()
        except FileNotFoundError:
            continue
        touched.extend((info.st_mtime, info.st_ctime))
    return max(touched, default=0)


def protect_reflog(path: Path, *, admin: Path | None = None) -> None:
    prefix = (f"--git-dir={admin}", f"--work-tree={path}") if admin else ()
    reflog = output(path, *prefix, "reflog", "show", "--format=%H", "--max-count=257", "HEAD")
    lines = reflog.splitlines()
    commits = tuple(dict.fromkeys(lines))
    if len(lines) > 256 or any(not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", sha) for sha in commits):
        raise UnverifiedGit("worktree reflog could not be verified")
    if commits and output(path, *prefix, "rev-list", "--max-count=1", *commits, "--not",
                          "--branches", "--tags", "--remotes", "--glob=refs/hermes/archive/*"):
        raise UnverifiedGit("worktree reflog contains otherwise unreferenced commits")
