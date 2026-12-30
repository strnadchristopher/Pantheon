"""Retention contracts exercised on private worktrees and profile homes."""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path
from types import SimpleNamespace

import pytest

from agent.janitor import disk, git_safety, service, worktrees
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
    (repo / ".gitignore").write_text("/target/\n/node_modules/\n/dist/\n/.venv/\n__pycache__/\n.pytest_cache/\n/.env\n")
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
    (Kind.WORKTREE, Evidence(identity=True, safe_reason="merged"), True, True, True, "merged"),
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
    ("lock", "locked"),
    ("recent", "requires 24 hours"),
])
def test_worktree_protections_hold_on_apply(checkout, change, reason):
    repo, tree, ledger = checkout
    if change in {"dirty", "staged"}:
        (tree / "README").write_text("changed")
    if change == "staged":
        git(tree, "add", "README")
    if change == "untracked":
        (tree / "manual.txt").touch()
    if change == "empty manual directory":
        (tree / "manual-empty").mkdir()
    if change == "ignored manual":
        (tree / ".env").write_text("fixture only")
    if change == "lock":
        git(repo, "worktree", "lock", "--reason", "manual", str(tree))
    report = run(ledger=ledger, now=None if change == "recent" else later(), apply=True,
                 purge=change != "recent")
    kept = decision(report, tree)
    assert kept["action"] == "keep" and reason in kept["reason"]
    assert tree.is_dir()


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
    (tree / "README").write_text("keep working changes")
    output = tree / name
    output.mkdir()
    (output / "generated").write_bytes(b"x" * 4096)
    ledger.record(output, Kind.BUILD if name in {"target", "node_modules", "dist", ".venv"} else Kind.CACHE,
                  "session-one", "fixture build", worktree=tree)
    result = run(ledger=ledger, now=later(), apply=True, automatic=True)
    assert decision(result, output)["action"] == "remove"
    assert tree.exists() and not output.exists()


@pytest.mark.parametrize(("mutation", "removed"), [
    ("manual file", True), ("tracked output", False), ("replacement", True),
    ("recent parent", False), ("dirty worktree", True),
])
def test_rebuildable_directory_uses_live_git_and_activity(checkout, mutation, removed):
    _, tree, ledger = checkout
    (tree / "README").write_text("keep working changes")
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
    result = run(ledger=ledger, now=None if mutation == "recent parent" else later(), apply=True, automatic=True)
    assert decision(result, output)["action"] == ("remove" if removed else "keep")
    assert output.is_dir() is not removed


def test_rebuildable_directory_keeps_staged_deletion(checkout):
    _, tree, ledger = checkout
    output = tree / "node_modules"
    output.mkdir()
    source = output / "source"
    source.write_text("committed source")
    git(tree, "add", "-f", str(source))
    git(tree, "commit", "-m", "track source under output")
    git(tree, "rm", "--cached", str(source))
    source.write_text("uncommitted work")
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert decision(report, output)["action"] == "keep"
    assert source.read_text() == "uncommitted work"


@pytest.mark.parametrize("change", ["unstaged root", "staged nested", "ignored nested", "hidden nested"])
def test_rebuildable_directory_requires_committed_ignore_rules(checkout, change):
    repo, tree, ledger = checkout
    nested = tree / "packages" / "frontend"
    nested.mkdir(parents=True)
    ignore = tree / ".gitignore" if change == "unstaged root" else nested / ".gitignore"
    if change == "ignored nested":
        (repo / ".git/info/exclude").write_text("packages/frontend/.gitignore\n")
    elif ignore != tree / ".gitignore":
        ignore.write_text("# package rules\n")
        git(tree, "add", str(ignore))
        git(tree, "commit", "-m", "track package ignore rules")
        if change == "hidden nested":
            git(tree, "update-index", "--assume-unchanged", str(ignore))
    with ignore.open("a") as file:
        file.write("node_modules/\n")
    if change == "staged nested":
        git(tree, "add", str(ignore))
    output = nested / "node_modules"
    output.mkdir()
    (output / "source").write_text("uncommitted work")
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert decision(report, output)["action"] == "keep"
    assert (output / "source").read_text() == "uncommitted work"


def test_rebuildable_directory_accepts_repository_exclude_rules(checkout):
    repo, tree, ledger = checkout
    (repo / ".git/info/exclude").write_text("custom-output/\n")
    (tree / ".env").touch()
    output = tree / "custom-output"
    output.mkdir()
    (output / "generated").touch()
    config = Settings.validate({"rebuildable": ["custom-output"]})
    report = run(ledger=ledger, config=config, now=later(), apply=True, purge=True)
    assert decision(report, output)["action"] == "remove" and not output.exists()


def test_prune_only_when_every_missing_worktree_is_owned(checkout, tmp_path):
    repo, tree, ledger = checkout
    old = tmp_path / "external"
    git(repo, "worktree", "add", "-b", "external", str(old))
    shutil.rmtree(old)
    shutil.rmtree(tree)
    blocked = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert any("unowned" in row["reason"] for row in blocked["items"]), blocked
    assert decision(blocked, tree)["action"] == "keep"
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
    assert decision(report, tree)["action"] == "keep"
    with ledger.connect() as db:
        assert ledger.get(db, tree) is not None
    assert (repo / ".git/worktrees" / tree.name / "index").is_file()


def test_missing_worktree_keeps_ownership_until_prune_is_due(checkout):
    _, tree, ledger = checkout
    admin = Path(git(tree, "rev-parse", "--absolute-git-dir"))
    shutil.rmtree(tree)
    early = run(ledger=ledger, apply=True)
    assert decision(early, tree)["action"] == "keep" and admin.is_dir()
    due = run(ledger=ledger, now=later(), apply=True)
    assert decision(due, admin)["action"] == "remove"
    with ledger.connect() as db:
        assert ledger.get(db, tree) is None
    assert not admin.exists()


def test_missing_worktree_keeps_ownership_when_git_omits_damaged_metadata(checkout):
    repo, tree, ledger = checkout
    admin = Path(git(tree, "rev-parse", "--absolute-git-dir"))
    shutil.rmtree(tree)
    (admin / "gitdir").unlink()
    assert str(tree) not in git(repo, "worktree", "list", "--porcelain")
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert decision(report, tree)["action"] == "keep"
    with ledger.connect() as db:
        assert ledger.get(db, tree) is not None
    assert (admin / "index").is_file()


def test_missing_worktree_can_be_pruned_after_its_linked_source_is_removed(checkout, tmp_path):
    repo, source, ledger = checkout
    child = add_tree(source, tmp_path / "child", "child")
    ledger.record(child, Kind.WORKTREE, "fixture", "created from another lane", repo=source, branch="child")
    admin = Path(git(child, "rev-parse", "--absolute-git-dir"))
    assert decision(run(ledger=ledger, apply=True), child)["action"] == "keep"
    git(repo, "worktree", "remove", str(source))
    shutil.rmtree(child)
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert decision(report, admin)["action"] == "remove"
    assert not admin.exists()


def test_prune_rechecks_git_metadata_after_starting_audit(checkout, monkeypatch):
    repo, tree, ledger = checkout
    admin = Path(git(tree, "rev-parse", "--absolute-git-dir"))
    shutil.rmtree(tree)
    begin = ledger.begin_removal

    def begin_with_staged_change(*args, **kwargs):
        audit_id = begin(*args, **kwargs)
        git(repo, f"--git-dir={admin}", f"--work-tree={repo}", "update-index", "--force-remove", "README")
        return audit_id

    monkeypatch.setattr(ledger, "begin_removal", begin_with_staged_change)
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert decision(report, tree)["action"] == "keep"
    assert (admin / "index").is_file()
    [audit] = ledger.audit()
    assert audit["outcome"] == "error" and "candidates changed" in audit["reason"]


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


def test_idle_loop_seeds_then_removes_qualifying_worktree_and_scratch(checkout, tmp_path, monkeypatch):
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
    assert not scratch.exists() and not tree.exists()
    assert "removed 2" in events[-1] and "1 worktree" in events[-1]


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


@pytest.fixture
def local_worktrees(tmp_path):
    repo, root = tmp_path / "local", tmp_path / "agent-lanes"
    repo.mkdir()
    root.mkdir()
    git(repo, "init", "-b", "main")
    git(repo, "config", "user.name", "Fixture")
    git(repo, "config", "user.email", "fixture@example.invalid")
    (repo / "README").write_text("seed\n")
    (repo / ".gitignore").write_text("node_modules/\n.evidence/\n.env\ncustom-output/\n")
    git(repo, "add", ".")
    git(repo, "commit", "-m", "base")
    return repo, root, Ledger(tmp_path / "empty-profile")


def add_tree(repo, path, branch="lane"):
    git(repo, "worktree", "add", "-b", branch, str(path))
    return path


def test_adopts_registered_linked_worktrees_only_inside_root(local_worktrees, tmp_path):
    repo, root, ledger = local_worktrees
    group = root / "group"
    group.mkdir()
    tree = add_tree(repo, group / "inside")
    outside = add_tree(repo, tmp_path / "outside", "outside")
    (root / "alias").symlink_to(outside, target_is_directory=True)
    main = root / "other-repo"
    main.mkdir()
    git(main, "init")
    config = Settings.validate({"worktree_roots": [str(root)]})
    now = time.time()
    preview = run(config=config, ledger=ledger, now=now)
    assert [row["path"] for row in preview["items"]] == [str(tree)]
    assert str(root) in decision(preview, tree)["reason"]
    assert not ledger.path.exists()
    run(config=config, ledger=ledger, now=now, apply=True)
    with ledger.connect() as db:
        [entry] = ledger.entries(db)
        assert entry.adopted_root == root and entry.created == now
    assert outside.is_dir() and main.is_dir()


def test_merged_local_worktree_grace_and_recreation_audit(local_worktrees):
    repo, root, ledger = local_worktrees
    tree = add_tree(repo, root / "merged")
    git(tree, "commit", "--allow-empty", "-m", "lane work")
    git(repo, "merge", "--no-ff", "lane")
    (tree / "node_modules").mkdir()
    (tree / "node_modules" / "artifact").write_bytes(b"x" * 4096)
    config = Settings.validate({"worktree_roots": [str(root)]})
    now = time.time()
    kept = decision(run(config=config, ledger=ledger, now=now + DAY / 2,
                        automatic=True, apply=True), tree)
    assert kept["action"] == "keep" and "24 hours" in kept["reason"]
    plan = run(config=config, ledger=ledger, now=now + DAY * 2)
    assert decision(plan, tree)["action"] == "would remove"
    head = git(repo, "rev-parse", "lane")
    result = run(config=config, ledger=ledger, now=now + DAY * 2, automatic=True, apply=True)
    assert decision(result, tree)["action"] == "remove"
    assert not tree.exists() and result["bytes_freed"] >= 4096
    [audit] = ledger.audit()
    assert (audit["repo"], audit["branch"], audit["head"]) == (str(repo), "lane", head)
    assert str(root) in audit["reason"]
    git(repo, "worktree", "add", str(tree), "lane")
    assert git(tree, "rev-parse", "HEAD") == head


def test_unmerged_worktree_waits_for_idle_age_and_keeps_branch(local_worktrees):
    repo, root, ledger = local_worktrees
    tree = add_tree(repo, root / "unmerged")
    git(tree, "commit", "--allow-empty", "-m", "local only")
    head = git(tree, "rev-parse", "HEAD")
    config = Settings.validate({"worktree_roots": [str(root)], "worktree_days": 3})
    now = time.time()
    kept = decision(run(config=config, ledger=ledger, now=now + 2 * DAY, automatic=True), tree)
    assert kept["action"] == "keep" and "3 days" in kept["reason"]
    assert decision(run(config=config, ledger=ledger, now=now + 4 * DAY, automatic=True, apply=True),
                    tree)["action"] == "remove"
    assert not tree.exists() and git(repo, "rev-parse", "lane") == head


@pytest.mark.parametrize("content", ["dirty", "untracked", "unknown ignored", "not due"])
def test_strips_unrecorded_ignored_outputs_but_keeps_checkout(local_worktrees, content):
    repo, root, ledger = local_worktrees
    tree = add_tree(repo, root / "lane")
    output = tree / "node_modules"
    output.mkdir()
    (output / "fixture").write_text("rebuildable")
    if content == "dirty":
        (tree / "README").write_text("uncommitted")
    elif content == "untracked":
        (tree / "notes.txt").touch()
    elif content == "unknown ignored":
        (tree / ".env").write_text("fixture only")
    else:
        git(tree, "commit", "--allow-empty", "-m", "unmerged")
    config = Settings.validate({"worktree_roots": [str(root)]})
    now = time.time() + 8 * DAY
    result = run(config=config, ledger=ledger, now=now, apply=True, automatic=True)
    assert decision(result, tree)["action"] == "keep"
    assert decision(result, output)["action"] == "remove"
    assert tree.is_dir() and not output.exists()
    if content == "unknown ignored":
        assert "ignored" in decision(result, tree)["reason"]
        assert (tree / ".env").is_file()


def test_detached_head_must_be_reachable_from_a_durable_ref(local_worktrees):
    repo, root, ledger = local_worktrees
    tree = root / "detached"
    git(repo, "worktree", "add", "--detach", str(tree))
    git(tree, "commit", "--allow-empty", "-m", "detached only")
    head = git(tree, "rev-parse", "HEAD")
    config = Settings.validate({"worktree_roots": [str(root)]})
    kept = decision(run(config=config, ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert kept["action"] == "keep" and "detached HEAD" in kept["reason"]
    git(repo, "tag", "keep-detached", head)
    removed = decision(run(config=config, ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert removed["action"] == "remove"
    assert git(repo, "rev-parse", "keep-detached") == head


def test_settles_gone_records_without_repeating_them(local_worktrees, tmp_path):
    _, _, ledger = local_worktrees
    scratch = tmp_path / "already-deleted"
    scratch.mkdir()
    ledger.record(scratch, Kind.SCRATCH, "agent", "fixture")
    scratch.rmdir()
    assert decision(run(ledger=ledger), scratch)["action"] == "would drop"
    result = run(ledger=ledger, apply=True, automatic=True)
    assert decision(result, scratch)["action"] == "drop" and result["removed"] == 0
    assert not run(ledger=ledger)["items"]


def test_default_roots_follow_pantheon_checkout_convention(local_worktrees, monkeypatch):
    repo, root, ledger = local_worktrees
    managed = repo / ".worktrees"
    managed.mkdir()
    lane = add_tree(repo, managed / "managed")
    outside = add_tree(repo, root / "unconfigured", "outside")
    monkeypatch.chdir(repo)
    report = run(ledger=ledger, now=later(), automatic=True, apply=True)
    assert decision(report, lane)["action"] == "remove"
    assert not lane.exists() and outside.exists()


def test_workspace_inside_linked_checkout_discovers_siblings(local_worktrees, monkeypatch):
    repo, _, ledger = local_worktrees
    managed = repo / ".worktrees"
    managed.mkdir()
    source = add_tree(repo, managed / "source", "source")
    sibling = add_tree(repo, managed / "sibling", "sibling")
    monkeypatch.chdir(source)
    report = run(ledger=ledger, now=later(), automatic=True, apply=True, protected=(source,))
    assert decision(report, sibling)["action"] == "remove"
    assert source.is_dir() and not sibling.exists()


def test_implicit_roots_skip_bare_repository_with_linked_workspace(checkout):
    repo, _, _ = checkout
    bare = Path(git(repo, "remote", "get-url", "origin"))
    managed = bare / ".worktrees"
    managed.mkdir()
    tree = add_tree(bare, managed / "bare-lane", "bare-lane")
    assert worktrees.implicit_roots([], [tree]) == {}


@pytest.mark.parametrize("signal", ["cwd", "argument"])
def test_live_process_keeps_worktree_and_outputs(local_worktrees, signal):
    repo, root, ledger = local_worktrees
    tree = add_tree(repo, root / "active")
    (tree / "node_modules").mkdir()
    cwd = tree if signal == "cwd" else root
    args = [str(tree / "node_modules" / "fixture")] if signal == "argument" else []
    with subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)", *args], cwd=cwd) as process:
        try:
            config = Settings.validate({"worktree_roots": [str(root)]})
            row = decision(run(config=config, ledger=ledger, now=later(), automatic=True, apply=True), tree)
            assert row["action"] == "keep" and "live process" in row["reason"]
            assert (tree / "node_modules").is_dir()
        finally:
            process.terminate()


def test_live_recorded_owner_keeps_checkout(checkout):
    from agent.idle_schedule import _owner_record

    repo, tree, ledger = checkout
    ledger.record(tree, Kind.WORKTREE, "test-session", "live owner", repo=repo, branch="agent", owner=_owner_record())
    row = decision(run(ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert row["action"] == "keep" and "recorded owner" in row["reason"]


@pytest.mark.parametrize("operation", ["merge", "bisect"])
def test_git_operation_blocks_checkout_removal_and_build_stripping(local_worktrees, operation):
    repo, root, ledger = local_worktrees
    tree = add_tree(repo, root / "in-progress")
    (tree / "node_modules").mkdir()
    if operation == "merge":
        git(repo, "checkout", "-b", "diverged")
        git(repo, "commit", "--allow-empty", "-m", "right")
        git(tree, "commit", "--allow-empty", "-m", "left")
        git(tree, "merge", "--no-commit", "diverged")
    else:
        git(tree, "commit", "--allow-empty", "-m", "second")
        git(tree, "bisect", "start")
    config = Settings.validate({"worktree_roots": [str(root)]})
    row = decision(run(config=config, ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert row["action"] == "keep" and "operation in progress" in row["reason"]
    assert (tree / "node_modules").is_dir()


def test_repository_stashes_survive_removal_from_both_checkouts(checkout):
    repo, tree, ledger = checkout
    for worktree in (repo, tree):
        (worktree / "README").write_text(f"stashed in {worktree.name}")
        (worktree / "untracked-fixture").write_text("also stashed")
        git(worktree, "stash", "push", "--include-untracked")
    stash = git(repo, "stash", "list", "--format=%H")
    row = decision(run(ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert row["action"] == "remove" and not tree.exists()
    assert git(repo, "stash", "list", "--format=%H") == stash
    assert "stashed in agent-tree" in git(repo, "stash", "show", "-p", "stash@{0}")
    assert "stashed in project" in git(repo, "stash", "show", "-p", "stash@{1}")
    assert "untracked-fixture" in git(repo, "stash", "show", "--include-untracked", "--name-only", "stash@{0}")


def test_live_cleanup_uses_cached_git_refs_even_if_pr_cannot_be_queried(checkout):
    repo, tree, ledger = checkout
    git(repo, "remote", "set-url", "origin", "https://fixture.invalid/project")
    row = decision(run(ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert row["action"] == "remove"
    assert git(repo, "rev-parse", "agent") == git(repo, "rev-parse", "origin/published")


@pytest.mark.parametrize("fresh_ledger", [False, True])
def test_pressure_bypasses_schedule_and_shortens_only_merged_and_build_age(local_worktrees, monkeypatch, fresh_ledger):
    from datetime import UTC, datetime

    repo, root, ledger = local_worktrees
    merged = add_tree(repo, root / "merged")
    unmerged = add_tree(repo, root / "unmerged", "unmerged")
    git(unmerged, "commit", "--allow-empty", "-m", "local work")
    output = unmerged / "node_modules"
    output.mkdir()
    (output / "artifact").write_bytes(b"x" * 4096)
    now = time.time() + 2 * 3600
    if not fresh_ledger:
        with ledger.locked(), ledger.connect(write=True) as db:
            ledger.set_state(db, "idle", {"last_run_at": datetime.fromtimestamp(now, UTC).isoformat()})
    config = Settings.validate({"worktree_roots": [str(root)], "warn_mib": 300, "act_mib": 200, "critical_mib": 100})
    monkeypatch.setattr(disk, "Ledger", lambda: ledger)
    monkeypatch.setattr(disk, "_free", lambda path: 150 * disk.MIB if path == root else 400 * disk.MIB)
    monkeypatch.setattr(disk, "time", SimpleNamespace(time=lambda: now))
    monkeypatch.setattr(service, "settings", lambda: config)

    events = []
    service.maybe_run_idle(0, events.append)

    assert not merged.exists() and unmerged.exists() and not output.exists()
    assert "1 build" in events[0] and "1 worktree" in events[0] and "bytes" in events[0]
    with ledger.connect() as db:
        assert ledger.state(db, "last_run")["source"] == "disk pressure"


def test_pressure_keeps_fresh_worktree_and_outputs(local_worktrees):
    repo, root, ledger = local_worktrees
    tree = add_tree(repo, root / "fresh")
    (tree / "node_modules").mkdir()
    config = Settings.validate({"worktree_roots": [str(root)]})
    result = run(config=config, ledger=ledger, now=time.time() + 1800, apply=True, automatic=True, pressure=True)
    assert decision(result, tree)["action"] == "keep"
    assert decision(result, tree / "node_modules")["action"] == "keep"


def test_configured_names_skip_symlink_and_require_git_to_ignore_directory(local_worktrees):
    repo, root, ledger = local_worktrees
    tree = add_tree(repo, root / "lane")
    (tree / "custom-output").mkdir()
    (tree / "node_modules").symlink_to(tree / "custom-output", target_is_directory=True)
    (tree / ".gitignore").write_text("custom-output/\nnode_modules\n!coverage/\ncoverage/*\n")
    git(tree, "commit", "-am", "configure ignore rules")
    (tree / "coverage").mkdir()
    (tree / "coverage" / "file").touch()
    config = Settings.validate({"worktree_roots": [str(root)],
                                "rebuildable": ["custom-output", "node_modules", "coverage"]})
    result = run(config=config, ledger=ledger, now=later(), apply=True, automatic=True)
    assert decision(result, tree)["action"] == "keep"
    assert decision(result, tree / "custom-output")["action"] == "remove"
    assert (tree / "node_modules").is_symlink() and (tree / "coverage" / "file").is_file()


def test_per_worktree_ref_preserves_otherwise_unreachable_commit(checkout):
    _, tree, ledger = checkout
    head = git(tree, "commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "private work")
    git(tree, "update-ref", "refs/worktree/fixture", head)
    row = decision(run(ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert row["action"] == "keep" and "per-worktree refs" in row["reason"]
    assert git(tree, "rev-parse", "refs/worktree/fixture") == head


def test_apply_rechecks_checkout_after_pending_audit(checkout, monkeypatch):
    _, tree, ledger = checkout
    begin = ledger.begin_removal

    def begin_with_change(*args, **kwargs):
        audit_id = begin(*args, **kwargs)
        (tree / ".env").write_text("newly arrived fixture")
        return audit_id

    monkeypatch.setattr(ledger, "begin_removal", begin_with_change)
    row = decision(run(ledger=ledger, now=later(), apply=True, automatic=True), tree)
    assert row["action"] == "error" and "ignored content" in row["reason"]
    assert (tree / ".env").is_file()
    [audit] = ledger.audit()
    assert audit["outcome"] == "error" and audit["bytes_freed"] == 0


def test_failed_checkout_recheck_keeps_builds_until_next_pass(checkout, monkeypatch):
    _, tree, ledger = checkout
    output = tree / "node_modules"
    output.mkdir()
    (output / "fixture").write_text("build output")
    ledger.record(output, Kind.BUILD, "session-one", "recorded build", worktree=tree)
    begin = ledger.begin_removal

    def begin_with_edit(*args, **kwargs):
        audit_id = begin(*args, **kwargs)
        (tree / "README").write_text("live edit")
        return audit_id

    with monkeypatch.context() as patch:
        patch.setattr(ledger, "begin_removal", begin_with_edit)
        report = run(ledger=ledger, now=later(), apply=True, automatic=True)
    assert decision(report, tree)["action"] == "error"
    assert decision(report, output)["action"] == "keep" and output.is_dir()
    assert len(ledger.audit()) == 1
    assert decision(run(ledger=ledger, apply=True, automatic=True), output)["action"] == "keep"


def test_checkout_checks_for_new_files_after_liveness_scan(checkout, monkeypatch):
    _, tree, ledger = checkout
    inactive = service._assert_inactive

    def check_then_edit(*args):
        inactive(*args)
        (tree / ".env").write_text("new ignored data")

    monkeypatch.setattr(service, "_assert_inactive", check_then_edit)
    report = run(ledger=ledger, now=later(), apply=True)
    assert decision(report, tree)["action"] == "error"
    assert (tree / ".env").read_text() == "new ignored data"


def test_build_removal_keeps_output_when_ancestor_is_replaced(checkout, monkeypatch):
    _, tree, ledger = checkout
    (tree / ".env").touch()
    parent = tree / "package"
    output = parent / "node_modules"
    output.mkdir(parents=True)
    survivor = output / "fixture"
    survivor.touch()
    (tree / ".gitignore").write_text("node_modules/\n.env\n")
    git(tree, "commit", "-am", "ignore nested output")
    snapshot = worktrees.build_snapshot
    inspections = 0

    def inspect_then_move(*args):
        nonlocal inspections
        state = snapshot(*args)
        inspections += 1
        if inspections == 2:
            moved = parent.rename(tree / "old-package")
            parent.mkdir()
            (moved / output.name).rename(output)
        return state

    monkeypatch.setattr(worktrees, "build_snapshot", inspect_then_move)
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert decision(report, output)["action"] == "error"
    assert survivor.is_file()


@pytest.mark.parametrize("kind", [Kind.SCRATCH, Kind.ROTATED_LOG])
def test_recorded_removal_keeps_replacement_seen_during_liveness_scan(checkout, tmp_path, monkeypatch, kind):
    _, _, ledger = checkout
    path = tmp_path / "retained-resource"
    make = path.mkdir if kind is Kind.SCRATCH else path.touch
    make()
    ledger.record(path, kind, "fixture", "temporary resource")
    inactive = service._assert_inactive

    def check_then_replace(entry):
        inactive(entry)
        if entry.path == path:
            path.rename(path.with_suffix(".old"))
            make()

    monkeypatch.setattr(service, "_assert_inactive", check_then_replace)
    report = run(ledger=ledger, now=later(), apply=True, purge=True)
    assert decision(report, path)["action"] == "error" and path.exists()


def test_checkout_removal_and_status_have_minutes_to_finish(checkout, monkeypatch):
    _, tree, ledger = checkout
    deadlines = {}
    run_git = git_safety.run_git

    def observe_deadline(args, **kwargs):
        if "status" in args or args[:2] == ["worktree", "remove"]:
            deadlines["status" if "status" in args else "remove"] = kwargs["timeout"]
        return run_git(args, **kwargs)

    monkeypatch.setattr(git_safety, "run_git", observe_deadline)
    assert decision(run(ledger=ledger, now=later(), apply=True), tree)["action"] == "remove"
    assert deadlines.keys() == {"status", "remove"}
    assert all(value >= 120 for value in deadlines.values())


def test_timed_out_git_removal_is_audited_and_rechecked(checkout, monkeypatch):
    repo, tree, ledger = checkout
    output = tree / "node_modules"
    output.mkdir()
    (output / "fixture").touch()
    run_git = git_safety.run_git

    def expire_removal(args, **kwargs):
        if args[:2] == ["worktree", "remove"]:
            # A real git with a tiny timeout can finish some of the deletion before it is killed.
            raise subprocess.TimeoutExpired(["git", *args], 0)
        return run_git(args, **kwargs)

    with monkeypatch.context() as patch:
        patch.setattr(git_safety, "run_git", expire_removal)
        report = run(ledger=ledger, now=later(), apply=True)
    assert decision(report, tree)["action"] == "error"
    [audit] = ledger.audit()
    assert audit["outcome"] == "error" and "timed out" in audit["reason"]
    assert output.is_dir()

    # An interrupted deletion can leave tracked files missing from a registered checkout.
    (tree / "README").unlink(missing_ok=True)
    report = run(ledger=ledger, apply=True, automatic=True)
    assert decision(report, tree)["action"] == "keep"
    assert (tree / ".git").is_file() and output.is_dir()
    assert str(tree) in git(repo, "worktree", "list", "--porcelain")


@pytest.mark.platforms("posix")
def test_failed_git_removal_audits_partial_checkout_and_preserves_its_survivors(checkout):
    repo, tree, ledger = checkout
    output = tree / "node_modules"
    output.mkdir()
    survivor = output / "fixture"
    survivor.touch()
    output.chmod(0o555)
    try:
        if os.access(output, os.W_OK):
            pytest.skip("fixture requires ordinary directory write permissions")
        report = run(ledger=ledger, now=later(), apply=True)
        assert decision(report, tree)["action"] == "error"
        [audit] = ledger.audit()
        assert audit["outcome"] == "error" and "Permission denied" in audit["reason"]
        assert survivor.is_file()
    finally:
        output.chmod(0o755)
    report = run(ledger=ledger, apply=True, automatic=True)
    assert decision(report, tree)["action"] == "keep" and survivor.is_file()
    assert git(repo, "rev-parse", "agent") == audit["head"]


def test_cleanup_settings_load_registered_defaults_and_yaml_lists(tmp_path):
    from hermes_cli.config import get_config_path

    path = get_config_path()
    path.write_text(f"cleanup:\n  worktree_roots: [{tmp_path}]\n  rebuildable: [artifacts]\n"
                    "  merged_grace_hours: 48\n", encoding="utf-8")
    config = service.settings()
    assert config.worktree_roots == [str(tmp_path)] and config.rebuildable == ["artifacts"]
    assert (config.merged_grace_hours, config.worktree_days, config.act_mib) == (48, 14, 3072)


def test_audit_uses_main_repository_when_recorded_from_a_linked_checkout(local_worktrees):
    repo, root, ledger = local_worktrees
    source = add_tree(repo, root / "source", "source")
    tree = add_tree(source, root / "child", "child")
    ledger.record(tree, Kind.WORKTREE, "fixture", "created from another lane", repo=source, branch="child")
    result = run(ledger=ledger, now=later(), apply=True, automatic=True)
    assert decision(result, tree)["action"] == "remove"
    [audit] = ledger.audit()
    assert audit["repo"] == str(repo) and audit["branch"] == "child"
    git(repo, "worktree", "remove", str(source))
    git(Path(audit["repo"]), "worktree", "add", audit["path"], audit["branch"])
    assert git(tree, "rev-parse", "HEAD") == audit["head"]


@pytest.fixture
def cleanup_pass_running():
    """Hold the ledger from another thread, as a cleanup pass does for minutes. Yields its release."""
    entered, release = threading.Event(), threading.Event()

    def hold():
        with Ledger().locked():
            entered.set()
            release.wait(30)

    holder = threading.Thread(target=hold, daemon=True)
    holder.start()
    assert entered.wait(5)
    yield release.set
    release.set()
    holder.join(5)


def recorded(path, *, within=5.0):
    ledger, deadline = Ledger(), time.monotonic() + within
    while True:
        with ledger.connect() as db:
            entry = ledger.get(db, path)
        if entry is not None or time.monotonic() > deadline:
            return entry
        time.sleep(0.02)


def test_process_completion_does_not_wait_for_a_cleanup_pass(cleanup_pass_running, monkeypatch):
    """The registry lock is taken on the gateway's event loop, so a finisher stuck on the ledger froze it."""
    from hermes_constants import get_hermes_home
    from terminal_backends.process_registry import ProcessRegistry, ProcessSession

    registry = ProcessRegistry()
    monkeypatch.setattr(registry, "_write_checkpoint", lambda *_a, **_k: None)
    session = ProcessSession(id="proc_during_cleanup", command="cmd", task_id="task", started_at=time.time())
    registry._running[session.id] = session
    finisher = threading.Thread(target=registry._finish_exited, args=(session, 0), daemon=True)
    finisher.start()
    finisher.join(10)
    assert not finisher.is_alive(), "completion waited for the cleanup pass"
    assert registry._lock.acquire(timeout=1)
    registry._lock.release()
    receipt = get_hermes_home() / "logs" / "process-results" / f"{session.id}.json"
    assert receipt.exists()
    assert recorded(receipt, within=0) is None
    cleanup_pass_running()
    assert recorded(receipt).kind is Kind.ROTATED_LOG


def test_record_queued_behind_a_pass_does_not_vouch_for_later_edits(cleanup_pass_running, tmp_path):
    from agent.janitor.ledger import record_created

    scratch = tmp_path / "scratch"
    scratch.mkdir()
    record_created(scratch, Kind.SCRATCH, "session", "queued scratch")
    (scratch / "notes").write_text("written after the record was queued")
    cleanup_pass_running()
    assert recorded(scratch) is not None
    report = run(apply=True, automatic=True, now=later())
    assert scratch.exists()
    assert decision(report, scratch)["action"] == "keep"
