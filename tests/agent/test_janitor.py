"""Retention contracts exercised on private worktrees and profile homes."""

from __future__ import annotations

import os
import shutil
import subprocess
import time
from pathlib import Path
from types import SimpleNamespace

import pytest

from agent.janitor import disk, git_safety, service
from agent.janitor.ledger import Ledger
from agent.janitor.policy import DAY, Entry, Evidence, Kind, decide
from agent.janitor.service import Settings, run


def git(path, *args):
    return subprocess.run(["git", "-C", str(path), *args], check=True, capture_output=True, text=True).stdout.strip()


@pytest.fixture
def checkout(tmp_path):
    repo, bare, tree = (tmp_path / name for name in ("project", "remote.git", "agent-tree"))
    repo.mkdir()
    git(repo, "init", "-b", "main")
    git(repo, "config", "user.name", "Fixture")
    git(repo, "config", "user.email", "fixture@example.invalid")
    (repo / "README").write_text("seed\n")
    (repo / ".gitignore").write_text("/target/\n/node_modules/\n/dist/\n/.venv/\n__pycache__/\n.pytest_cache/\n")
    git(repo, "add", ".")
    git(repo, "commit", "-m", "base")
    git(repo, "branch", "published")
    git(repo, "clone", "--bare", str(repo), str(bare))
    git(repo, "remote", "add", "origin", str(bare))
    git(repo, "fetch", "origin")
    git(repo, "worktree", "add", "-b", "agent", str(tree))
    ledger = Ledger(tmp_path / "profile")
    ledger.record(tree, Kind.WORKTREE, "session-one", "test worktree", repo=repo, branch="agent")
    return repo, tree, ledger


def decision(report, path):
    return next(item for item in report["items"] if item["path"] == str(path))


def later():
    return time.time() + 60 * DAY


@pytest.mark.parametrize(("kind", "evidence", "automatic", "purge", "allow", "why"), [
    (Kind.SCRATCH, Evidence(), False, False, False, "missing, replaced"),
    (Kind.SCRATCH, Evidence(identity=True, active=True), False, True, False, "in use"),
    (Kind.SCRATCH, Evidence(identity=True), False, True, False, "contents changed"),
    (Kind.SCRATCH, Evidence(identity=True, unchanged=True), True, False, False, "last 14 days"),
    (Kind.SCRATCH, Evidence(identity=True, unchanged=True), False, True, True, "scratch"),
    (Kind.BUILD, Evidence(identity=True, unchanged=True, modified_at=2 * DAY), True, False, False, "last 7 days"),
    (Kind.BUILD, Evidence(identity=True, unchanged=True), False, True, True, "build"),
    (Kind.CACHE, Evidence(identity=True, unchanged=True), False, True, True, "cache"),
    (Kind.ROTATED_LOG, Evidence(identity=True, unchanged=True), False, True, True, "rotated"),
    (Kind.LOG, Evidence(identity=True, unchanged=True), False, True, False, "current"),
    (Kind.LOCK, Evidence(identity=True, unchanged=True), False, True, False, "lock owner"),
    (Kind.LOCK, Evidence(identity=True, unchanged=True, lock_abandoned=True), True, True, False, "manual"),
    (Kind.LOCK, Evidence(identity=True, unchanged=True, lock_abandoned=True), False, True, True, "exited"),
    (Kind.WORKTREE, Evidence(identity=True), False, True, False, "safety could not be verified"),
    (Kind.WORKTREE, Evidence(identity=True, safe_reason="merged"), True, True, False, "manual"),
    (Kind.WORKTREE, Evidence(identity=True, safe_reason="merged", git_protection="stash"), False, True, False, "stash"),
    (Kind.WORKTREE, Evidence(identity=True, safe_reason="merged"), False, True, True, "merged"),
])
def test_policy_decision_has_reason(kind, evidence, automatic, purge, allow, why):
    entry = Entry(Path("/fixture"), kind, "agent", "fixture", 0, 0, 1, 1)
    result = decide(entry, evidence, now=8 * DAY, retain_days=7, scratch_days=14,
                    automatic=automatic, purge=purge)
    assert result.remove is allow
    assert why in result.reason


def test_dry_run_and_apply_only_remove_owned_clean_worktree(checkout, tmp_path):
    repo, tree, ledger = checkout
    manual = tmp_path / "user-tree"
    git(repo, "worktree", "add", "-b", "user", str(manual))
    report = run(ledger=ledger, now=later())
    assert decision(report, tree)["action"] == "would remove"
    with ledger.connect() as db:
        assert ledger.state(db, "last_run") is None
        assert db.execute("SELECT count(*) FROM audit").fetchone()[0] == 0
    report = run(ledger=ledger, now=later(), apply=True)
    assert report["removed"] == 1
    assert not tree.exists() and manual.exists()
    assert git(repo, "rev-parse", "agent") == git(repo, "rev-parse", "origin/published")
    with ledger.connect() as db:
        audit = db.execute("SELECT path, session, bytes_freed FROM audit").fetchone()
        assert tuple(audit) == (str(tree), "session-one", report["bytes_freed"])
        assert report["bytes_freed"] > 0


@pytest.mark.parametrize(("change", "reason"), [
    ("dirty", "uncommitted"),
    ("staged", "uncommitted"),
    ("untracked", "untracked"),
    ("empty manual directory", "untracked directory"),
    ("ignored manual", "ignored"),
    ("unpushed", "unpushed"),
    ("stash", "stash"),
    ("lock", "locked"),
    ("open PR", "open pull request"),
    ("open upstream PR", "open pull request"),
    ("unknown PR", "could not be verified"),
    ("recent", "last 7 days"),
])
def test_worktree_protections_hold_on_apply(checkout, monkeypatch, change, reason):
    repo, tree, ledger = checkout
    if change in {"dirty", "staged", "unpushed", "stash"}:
        (tree / "README").write_text("changed")
    if change in {"staged", "unpushed"}:
        git(tree, "add", "README")
    if change == "unpushed":
        git(tree, "commit", "-m", "local only")
    if change == "stash":
        git(tree, "stash", "push")
    if change == "untracked":
        (tree / "manual.txt").touch()
    if change == "empty manual directory":
        (tree / "manual-empty").mkdir()
    if change == "ignored manual":
        (tree / "target").mkdir()
        (tree / "target" / "manual.txt").touch()
    if change == "lock":
        git(repo, "worktree", "lock", "--reason", "manual", str(tree))
    if change in {"open PR", "open upstream PR", "unknown PR"}:
        git(repo, "remote", "set-url", "origin", "https://github.com/fixture/example.git")
        def gh(args, **kwargs):
            if args[1] == "api":
                assert args[2] == "repos/fixture/example"
                stdout = ('{"fork": true, "parent": {"full_name": "fixture/upstream"}}'
                          if change == "open upstream PR" else '{"fork": false}')
                return SimpleNamespace(returncode=0, stdout=stdout)
            assert args[:4] == ["gh", "pr", "list", "--repo"]
            linked = change == "open PR" or args[4] == "github.com/fixture/upstream"
            return SimpleNamespace(returncode=int(change == "unknown PR"),
                                   stdout='[{"number": 1}]' if linked else "[]")
        # Preserve real filesystem Git probes on the shared subprocess module.
        shell = subprocess.run
        def runtime(args, **kwargs):
            return gh(args, **kwargs) if args[0] == "gh" else shell(args, **kwargs)
        monkeypatch.setattr(git_safety.subprocess, "run", runtime)
    report = run(ledger=ledger, now=None if change == "recent" else later(), apply=True,
                 purge=change != "recent")
    kept = decision(report, tree)
    assert kept["action"] == "keep" and reason in kept["reason"]
    assert tree.is_dir()
    if change == "stash":
        assert git(repo, "stash", "list")


def test_ancestor_of_remote_default_is_eligible(checkout):
    repo, tree, ledger = checkout
    bare = Path(git(repo, "remote", "get-url", "origin"))
    (repo / "second").touch()
    git(repo, "add", "second")
    git(repo, "commit", "-m", "remote advanced")
    git(bare, "fetch", str(repo), "refs/heads/main:refs/heads/main")
    git(bare, "branch", "-D", "published")
    git(repo, "fetch", "--prune", "origin")
    assert "merged into a remote default branch" in decision(run(ledger=ledger, now=later()), tree)["reason"]


@pytest.mark.parametrize("name", ["target", "node_modules", "dist", ".venv", "__pycache__", ".pytest_cache"])
def test_recorded_ignored_outputs_clean_automatically(checkout, name):
    _, tree, ledger = checkout
    output = tree / name
    output.mkdir()
    (output / "generated").write_bytes(b"x" * 4096)
    ledger.record(output, Kind.BUILD if name in {"target", "node_modules", "dist", ".venv"} else Kind.CACHE,
                  "session-one", "fixture build", worktree=tree)
    result = run(ledger=ledger, now=later(), apply=True, automatic=True)
    assert decision(result, output)["action"] == "remove"
    assert tree.exists() and not output.exists()


@pytest.mark.parametrize("mutation", ["manual file", "tracked output", "replacement", "recent parent", "dirty worktree"])
def test_provenance_and_worktree_activity_protect_outputs(checkout, mutation):
    _, tree, ledger = checkout
    output = tree / "target"
    output.mkdir()
    (output / "generated").touch()
    ledger.record(output, Kind.BUILD, "session-one", "fixture build", worktree=tree)
    if mutation == "manual file":
        (output / "manual").write_text("user added")
    if mutation == "tracked output":
        git(tree, "add", "-f", "target/generated")
    if mutation == "replacement":
        output.rename(output.with_name("old-target"))
        output.mkdir()
    if mutation == "recent parent":
        ledger.touch(tree)
        with ledger.locked(), ledger.connect(write=True) as db:
            db.execute("UPDATE resources SET created = 0, last_used = 0 WHERE path = ?", (str(output),))
    if mutation == "dirty worktree":
        (tree / "README").write_text("working")
    result = run(ledger=ledger, now=None if mutation == "recent parent" else later(), apply=True, automatic=True)
    assert decision(result, output)["action"] == "keep"
    assert output.is_dir()


def test_prune_only_when_every_missing_worktree_is_owned(checkout, tmp_path):
    repo, tree, ledger = checkout
    old = tmp_path / "external"
    git(repo, "worktree", "add", "-b", "external", str(old))
    shutil.rmtree(old)
    shutil.rmtree(tree)
    plan = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert any("unowned" in row["reason"] for row in plan["items"]), plan
    assert (repo / ".git/worktrees" / tree.name).exists()
    # Restore the unregistered directory from the Git fixture so it is no longer stale.
    # The fixture then exercises a prune containing only the known missing checkout.
    old.mkdir()
    (old / ".git").write_text(f"gitdir: {repo / '.git/worktrees' / old.name}\n")
    result = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert any(row["kind"] == "git metadata" and row["action"] == "remove" for row in result["items"]), result
    assert not (repo / ".git/worktrees" / tree.name).exists()
    assert (repo / ".git/worktrees" / old.name).exists()


def test_scratch_ttl_rotated_log_and_stale_recorded_lock(tmp_path, monkeypatch):
    ledger = Ledger(tmp_path / "profile")
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    rotated, active, lock, unknown = [tmp_path / item for item in ("worker.log.1", "worker.log", "locked", "hand.lock")]
    for path in (rotated, active, lock, unknown):
        path.write_text("fixture")
    ledger.record(scratch, Kind.SCRATCH, "s", "scratch")
    ledger.record(rotated, Kind.ROTATED_LOG, "s", "rotation")
    ledger.record(active, Kind.LOG, "s", "worker")
    ledger.record(lock, Kind.LOCK, "s", "worktree lock", owner={"pid": 123})
    monkeypatch.setattr(service, "_owner_alive", lambda owner: False)
    run(ledger=ledger, now=time.time() + 10 * DAY, apply=True, automatic=True)
    assert not rotated.exists() and scratch.exists() and lock.exists()
    run(ledger=ledger, now=later(), apply=True)
    assert active.exists() and unknown.exists()
    assert not lock.exists() and not scratch.exists()


def test_disk_guard_probes_profileroot_and_workspace_and_rechecks_after_cleanup(tmp_path, monkeypatch):
    home, workspace = tmp_path / "home", tmp_path / "workspace"
    home.mkdir()
    workspace.mkdir()
    monkeypatch.setattr(disk, "get_hermes_home", lambda: home)
    monkeypatch.setattr(disk, "Ledger", lambda: Ledger(home))
    limits = Settings.validate({"warn_mib": 300, "act_mib": 200, "critical_mib": 100})
    space = {home: 250, workspace: 50}
    monkeypatch.setattr(os, "statvfs", lambda path: SimpleNamespace(
        f_bavail=space[path], f_frsize=disk.MIB, f_bsize=1))
    assert disk.probe(limits, [home, workspace]).critical
    cleanup = []
    with Ledger(home).connect(write=True):
        pass
    def recover(**kwargs):
        cleanup.append(kwargs["source"])
        space[workspace] = 400
    monkeypatch.setattr(disk, "run", recover)
    state = disk.observe(workspace, config=limits)
    assert cleanup == ["disk pressure"]
    assert state.level is disk.Level.WARN and state.path == str(home)
    result = disk.observe(workspace, config=limits).result()
    assert result["level"] == "warn"
    assert result["free_bytes"] == 250 * disk.MIB
    space[workspace] = 80
    monkeypatch.setattr(disk, "settings", lambda: limits)
    with pytest.raises(OSError, match="model downloads are paused"):
        disk.admit_heavy(workspace)
    assert len(cleanup) == 1


@pytest.mark.parametrize(("command", "heavy"), [
    ("git clone https://example.invalid/example", True),
    ("git worktree list", False),
    ("git -C /fixtures worktree add lane", True),
    ("cd project && cargo build", True),
    ("echo hi\nnpm ci", True),
    ("bash -lc 'ollama pull fixture'", True),
    ("python -m venv .venv", True),
    ("df -h; git status", False),
    ("echo cargo build", False),
    ("python -m pip list", False),
    ("env BUILD=1 npm run build", True),
])
def test_known_heavy_commands(command, heavy):
    assert disk.heavy_command(command) is heavy


def test_hidden_changes_and_worktree_only_reflog_are_preserved(checkout):
    _, tree, ledger = checkout
    git(tree, "update-index", "--assume-unchanged", "README")
    (tree / "README").write_text("hidden change")
    assert not git(tree, "status", "--short")
    result = run(ledger=ledger, now=later(), apply=True)
    assert "index flags" in decision(result, tree)["reason"]
    git(tree, "update-index", "--no-assume-unchanged", "README")
    git(tree, "checkout", "--", "README")
    git(tree, "checkout", "--detach")
    git(tree, "commit", "--allow-empty", "-m", "only in this checkout's reflog")
    git(tree, "checkout", "agent")
    result = run(ledger=ledger, now=later(), apply=True)
    assert "reflog" in decision(result, tree)["reason"]
    assert tree.is_dir()


def test_missing_worktree_with_staged_work_keeps_git_metadata(checkout):
    repo, tree, ledger = checkout
    (tree / "README").write_text("staged before the directory disappeared")
    git(tree, "add", "README")
    shutil.rmtree(tree)
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert any("staged changes" in row["reason"] for row in report["items"]), report
    assert (repo / ".git/worktrees" / tree.name / "index").is_file()


def test_interrupted_removal_has_a_durable_audit_entry(tmp_path):
    ledger = Ledger(tmp_path / "profile")
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    ledger.record(scratch, Kind.SCRATCH, "agent", "fixture")
    with ledger.locked(), ledger.connect(write=True) as db:
        ledger.begin_removal(db, time.time(), "scratch", str(scratch), "agent", "stale", 4096)
    scratch.rmdir()
    run(ledger=ledger, apply=True)
    [record] = ledger.audit()
    assert record["outcome"] == "removed" and record["bytes_freed"] == 4096
    assert "interrupted" in record["reason"]


def test_cli_defaults_to_preview_and_audit_names_creator(tmp_path):
    import json
    import sys

    ledger = Ledger()
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    (scratch / "fixture").write_text("fixture")
    ledger.record(scratch, Kind.SCRATCH, "agent-caller", "fixture unknown to other profiles")

    def cli(*args, check=True):
        return subprocess.run([sys.executable, "-m", "hermes_cli.main", "cleanup", *args],
                              capture_output=True, text=True, check=check, timeout=30)

    preview = cli("--json")
    assert decision(json.loads(preview.stdout), scratch)["action"] == "keep"
    assert scratch.is_dir() and not ledger.audit()
    assert cli("--purge", check=False).returncode != 0
    assert json.loads(cli("--apply", "--purge", "--json").stdout)["removed"] == 1
    [audit] = json.loads(cli("--audit", "--json").stdout)
    assert audit["session"] == "agent-caller"
    assert not scratch.exists()


def test_terminal_admission_replies_with_worst_disk_on_critical(tmp_path, monkeypatch):
    import json

    from tools import terminal_tool as terminal

    workspace = tmp_path / "workspace"
    workspace.mkdir()
    monkeypatch.setattr(os, "statvfs", lambda path: SimpleNamespace(f_bavail=1, f_frsize=disk.MIB, f_bsize=1))

    def acquisition_should_not_run(*args):
        pytest.fail("critical disk must block before acquiring a terminal environment")

    monkeypatch.setattr(terminal, "_acquire_env", acquisition_should_not_run)
    reply = json.loads(terminal.terminal_tool("cargo build", workdir=str(workspace), task_id="disk-fixture"))
    assert reply["status"] == "blocked", reply
    assert reply["disk"]["level"] == "critical"
    assert "paused" in reply["error"]


def test_terminal_provenance_captures_worktree_and_real_background_output(checkout, tmp_path):
    import json

    from terminal_backends.process_registry import process_registry
    from tools.terminal_tool import terminal_tool

    repo, _, _ = checkout
    tree = tmp_path / "new-lane"
    result = json.loads(terminal_tool(f"git worktree add -b terminal-lane {tree}",
                                     workdir=str(repo), task_id="capture-fixture", session_id="creator-fixture"))
    assert result["exit_code"] == 0, result
    result = json.loads(terminal_tool("mkdir target; printf fixture > target/output",
                                     background=True, notify_on_complete=False, workdir=str(tree),
                                     task_id="capture-fixture", session_id="creator-fixture"))
    process = process_registry.get(result["session_id"])
    assert process is not None and process._completion_event.wait(15), result
    ledger = Ledger()
    with ledger.connect() as db:
        worktree = ledger.get(db, tree)
        output = ledger.get(db, tree / "target")
    assert worktree.kind is Kind.WORKTREE and worktree.branch == "terminal-lane"
    assert output.kind is Kind.BUILD and output.worktree == tree
    assert worktree.session == output.session == "creator-fixture"


def test_idle_loop_seeds_then_removes_only_safe_kinds(checkout, tmp_path, monkeypatch):
    from datetime import UTC, datetime

    _, tree, ledger = checkout
    scratch = tmp_path / "idle-scratch"
    scratch.mkdir()
    ledger.record(scratch, Kind.SCRATCH, "agent-caller", "idle fixture")
    monkeypatch.setattr(service, "Ledger", lambda: ledger)
    monkeypatch.setattr(disk, "observe", lambda **kwargs: None)
    config = Settings.validate({})
    monkeypatch.setattr(service, "settings", lambda: config)
    events = []
    service.maybe_run_idle(1800, events.append)
    assert scratch.is_dir() and tree.is_dir()

    class Future(datetime):
        @classmethod
        def now(cls, tz=None):
            return cls.fromtimestamp(later(), tz or UTC)

    monkeypatch.setattr(service, "datetime", Future)
    service.maybe_run_idle(1799, events.append)
    assert scratch.is_dir()
    service.maybe_run_idle(1800, events.append)
    assert not scratch.exists() and tree.is_dir()
    assert "removed 1" in events[-1]


def test_rotating_worker_logs_preserves_provenance_and_keeps_hand_created_logs(tmp_path, monkeypatch):
    from hermes_cli import kanban_worker_log

    monkeypatch.setattr(kanban_worker_log, "worker_log_rotation_config", lambda: (4, 1))
    agent_log = tmp_path / "agent.log"
    with kanban_worker_log.open_worker_log(agent_log, session="agent-caller") as stream:
        stream.write(b"generated log")
    with kanban_worker_log.open_worker_log(agent_log, session="next-worker") as stream:
        stream.write(b"active")
    hand_log = tmp_path / "manual.log"
    hand_log.write_text("operator managed")
    with kanban_worker_log.open_worker_log(hand_log, session="agent-caller"):
        pass
    ledger = Ledger()
    result = run(ledger=ledger, now=later(), apply=True, automatic=True)
    retired = agent_log.with_suffix(".log.1")
    assert decision(result, retired)["action"] == "remove"
    [audit] = ledger.audit()
    assert audit["session"] == "agent-caller"
    assert agent_log.is_file()
    assert hand_log.with_suffix(".log.1").is_file()


def test_bind_mount_in_owned_directory_is_kept(tmp_path, monkeypatch):
    from agent.janitor import ledger as journal

    scratch = tmp_path / "scratch"
    scratch.mkdir()
    ledger = Ledger(tmp_path / "profile")
    ledger.record(scratch, Kind.SCRATCH, "agent", "temporary directory")
    monkeypatch.setattr(journal, "_mounts_within", lambda path: {scratch / "bind"})
    result = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert "contains a mount" in decision(result, scratch)["reason"]
    assert scratch.is_dir()
