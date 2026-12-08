"""Git evidence for the janitor. Never use force or delete a ref."""

from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path
from urllib.parse import urlparse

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
    env.update(LC_ALL="C", GIT_NO_LAZY_FETCH="1", GIT_OPTIONAL_LOCKS="0")
    return env


def git(path: Path, *args: str, optional: bool = False):
    env = _git_environment(path)
    result = run_git(harden_git_argv(args), cwd=path, env=env, timeout=8)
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


def worktree_record(entry: Entry) -> dict[str, str]:
    if entry.repo is None:
        raise UnverifiedGit("repository provenance is missing")
    records = worktrees(entry.repo)
    for record in records[1:]:
        if record["worktree"] == str(entry.path):
            if record.get("branch") != "refs/heads/" + (entry.branch or ""):
                raise UnverifiedGit("recorded branch no longer owns the worktree")
            return record
    raise UnverifiedGit("path is not a registered linked worktree")


def status(path: Path, *, ignored: bool = False) -> str:
    args = ["-c", "core.fsmonitor=false", "--no-optional-locks", "status", "--porcelain=v1",
            "-z", "--untracked-files=all", "--ignore-submodules=none"]
    if ignored:
        args.append("--ignored=matching")
    return git(path, *args).stdout


def has_stash(repo: Path) -> bool:
    result = git(repo, "show-ref", "--verify", "--quiet", "refs/stash", optional=True)
    if result.returncode not in (0, 1):
        raise UnverifiedGit("stash status could not be verified")
    return result.returncode == 0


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


def pushed_reason(repo: Path, head: str) -> str:
    refs = output(repo, "for-each-ref", "--format=%(objectname) %(refname) %(symref)", "refs/remotes")
    remotes = set(output(repo, "remote").splitlines())
    direct = []
    trunks = []
    for line in refs.splitlines():
        commit, ref, *symbolic = line.split()
        remote, _, branch = ref.removeprefix("refs/remotes/").partition("/")
        if remote not in remotes:
            continue
        if not symbolic:
            direct.append(commit)
        if (symbolic and branch == "HEAD") or branch in ("main", "master"):
            trunks.append(commit)
    if head in direct:
        return "clean worktree identical to a pushed ref"
    for trunk in set(trunks):
        result = git(repo, "merge-base", "--is-ancestor", head, trunk, optional=True)
        if result.returncode == 0:
            return "clean worktree merged into a remote default branch"
        if result.returncode != 1:
            raise UnverifiedGit("merge ancestry could not be verified")
    raise UnverifiedGit("branch has unpushed commits or no verified pushed ref")


def _protect_untracked_directories(path: Path) -> None:
    """Git status omits empty directories, including hand-created ignored directories."""
    tracked = git(path, "ls-files", "-z").stdout.split("\0")
    expected = {parent for name in tracked if name for parent in Path(name).parents}

    def raise_walk_error(exc: OSError) -> None:
        raise exc

    for root, dirs, _ in os.walk(path, onerror=raise_walk_error):
        for name in dirs:
            directory = Path(root) / name
            if directory.relative_to(path) not in expected:
                raise UnverifiedGit("checkout contains an untracked directory")


def inspect_worktree(entry: Entry, *, remove_checkout: bool) -> str | None:
    record = worktree_record(entry)
    if "locked" in record or "prunable" in record:
        raise UnverifiedGit("Git worktree is locked or marked prunable")
    if status(entry.path, ignored=remove_checkout):
        raise UnverifiedGit("checkout has uncommitted, untracked, or ignored files")
    flags = git(entry.path, "ls-files", "-v", "-z").stdout.split("\0")
    if any(record and (record[0] == "S" or record[0].islower()) for record in flags):
        raise UnverifiedGit("checkout has index flags that may hide uncommitted changes")
    assert entry.repo is not None
    if has_stash(entry.repo):
        raise UnverifiedGit("repository has a stash")
    if not remove_checkout:
        return None
    _protect_untracked_directories(entry.path)
    if private_worktree_refs(entry.path, _git_environment(entry.path)):
        raise UnverifiedGit("per-worktree refs contain otherwise unreferenced commits")
    protect_reflog(entry.path)
    reason = pushed_reason(entry.repo, record["HEAD"])
    if open_pull_request(entry.repo, entry.branch or ""):
        raise UnverifiedGit("branch has an open pull request")
    return reason


def checkout_activity(path: Path) -> float:
    locations = output(path, "rev-parse", "--path-format=absolute", "--git-path", "HEAD",
                       "--git-path", "logs/HEAD", "--git-path", "index").splitlines()
    if len(locations) != 3:
        raise UnverifiedGit("checkout metadata could not be verified")
    touched = []
    for location in locations:
        try:
            info = Path(location).lstat()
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
