from pathlib import Path

import pytest

from hermes_cli.upstream.cli import JOB_SCHEDULE, JOB_ZONE, briefing, register_weekly
from hermes_cli.upstream.intake import Commit, Intake, classify, git, topic
from hermes_cli.upstream.ledger import Item, Patch, State, timestamp


def commit(repo: Path, path: str, content: str, title: str) -> str:
    file = repo / path
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text(content, encoding="utf-8")
    git(repo, "add", "--", path)
    git(repo, "-c", "user.name=Fixture", "-c", "user.email=fixture@local", "commit", "-m", title)
    return git(repo, "rev-parse", "HEAD").stdout.strip()


@pytest.fixture
def fork(tmp_path):
    remote = tmp_path / "remote"
    remote.mkdir()
    git(remote, "init", "-b", "main")
    commit(remote, "overlap.txt", "shared\n", "Initial commit")
    repo = tmp_path / "pantheon"
    git(tmp_path, "clone", str(remote), str(repo))
    commit(repo, "overlap.txt", "Pantheon\n", "Maintain local edit")
    commit(repo, "pm/pantheon-owned-paths.txt", "native/\n", "Own the native surface")
    return Intake(home=tmp_path / "home", repo=repo, url=str(remote)), remote, repo


@pytest.mark.parametrize(
    ("subject", "paths", "owned", "expected"),
    [
        ("fix(provider): recover after a crash", ["provider.py"], set(), State.RECOMMENDED),
        ("feat(provider): add a model", ["provider.py"], set(), State.CONSIDER),
        ("fix: resolve a bug", ["provider.py"], {"provider.py"}, State.CONFLICTS),
        ("fix: recover", ["native/main.rs"], set(), State.CONFLICTS),
    ],
)
def test_classification_respects_maintenance_features_and_ownership(subject, paths, owned, expected):
    commit_info = Commit(Patch("sha", False), subject, paths)
    assert classify([commit_info], owned, ["native/"], False)[0] == expected


def test_topic_reuses_pr_and_scoped_prefix():
    assert topic("Merge pull request #34 from contributor/fix") == topic("Fix terminal (#34)")
    assert topic("fix(terminal)!: Recover") == topic("fix(terminal): Retain log")


def test_ledger_does_not_propose_decided_commits_and_dry_check_keeps_checkout_clean(fork):
    intake, remote, repo = fork
    commit(remote, "overlap.txt", "Upstream\n", "fix: avoid crash (#1)")
    commit(remote, "native/feature.txt", "source\n", "feat: improve native (#2)")
    commit(remote, "shared.txt", "source\n", "fix: repair shared bug (#3)")
    original = git(repo, "rev-parse", "HEAD").stdout
    groups = intake.scan(use_llm=False)

    assert [(group.category, group.conflict) for group in groups] == [
        (State.CONFLICTS, True), (State.CONFLICTS, False), (State.RECOMMENDED, False),
    ]
    intake.decide(groups[0].id, State.SKIPPED, "Keep Pantheon behavior")
    with pytest.raises(ValueError, match="already decided"):
        intake.decide(groups[0].id, State.SKIPPED, "Duplicate")
    before = intake.ledger_path.read_bytes()
    assert intake.scan(use_llm=False) == []
    assert briefing([]) == ""
    assert intake.ledger_path.read_bytes() == before
    assert intake.status()["count"] == 2
    assert git(repo, "rev-parse", "HEAD").stdout == original
    assert git(repo, "status", "--short").stdout == ""
    assert not list(intake.directory.glob("scan-*"))


def test_take_creates_review_branch_with_provenance_and_runs_focused_tests(fork):
    intake, remote, repo = fork
    commit(repo, "tests/example/test_module.py", "def test_patch(): pass\n", "Define focused test")
    commit(repo, "scripts/run_tests.sh", "#!/bin/sh\nprintf '%s' \"$1\" > test-ran\n", "Fixture test runner")
    sha = commit(remote, "example/module.py", "value = 1\n", "fix: repair example")
    [group] = intake.scan(use_llm=False)
    result = intake.decide(group.id, State.TAKEN)

    [item] = result["groups"]
    assert item["state"] == State.TAKEN and result["count"] == 0
    assert sha in git(repo, "show", "-s", "--format=%B", item["pantheon_commit"]).stdout
    [worktree] = list((intake.directory / "takes").iterdir())
    assert (worktree / "test-ran").read_text() == "tests/example/test_module.py"
    assert git(worktree, "branch", "--show-current").stdout.startswith("upstream/")
    assert git(repo, "branch", "--show-current").stdout.strip() == "main"


def test_briefing_records_conflict_paths_take_checks_and_checkout_readiness(fork):
    intake, remote, repo = fork
    commit(repo, "tests/example/test_module.py", "def test_patch(): pass\n", "Define focused test")
    commit(repo, "scripts/run_tests.sh", "#!/bin/sh\nexit 0\n", "Fixture test runner")
    commit(remote, "overlap.txt", "Upstream\n", "fix: avoid crash (#1)")
    commit(remote, "example/module.py", "value = 1\n", "fix: repair example (#2)")
    conflicting, clean = intake.scan(use_llm=False)
    status = intake.status()
    head = git(repo, "rev-parse", "HEAD").stdout.strip()
    by_id = {group["id"]: group for group in status["groups"]}
    assert status["head"] == head
    assert by_id[conflicting.id]["conflict_files"] == ["overlap.txt"]
    assert by_id[clean.id]["conflict_files"] == []
    assert by_id[clean.id]["base"] == head
    assert by_id[clean.id]["checks"] is None and by_id[clean.id]["review_branch"] is None

    taken = {group["id"]: group for group in intake.decide(clean.id, State.TAKEN)["groups"]}[clean.id]
    assert taken["checks"] == ["bash scripts/run_tests.sh tests/example/test_module.py"]
    assert taken["review_branch"].startswith("upstream/") and taken["review_branch"] in taken["reason"]
    # The checkout moving on makes the remaining group's conflict check stale, which the briefing shows.
    commit(repo, "notes.txt", "later\n", "Local work after the scan")
    moved = intake.status()
    assert moved["head"] != by_id[conflicting.id]["base"]


def test_a_ledger_without_recorded_evidence_reads_as_unrecorded_and_older_readers_ignore_it(fork):
    import json

    intake, remote, _repo = fork
    commit(remote, "shared.txt", "source\n", "fix: repair shared bug (#3)")
    [group] = intake.scan(use_llm=False)
    data = json.loads(intake.ledger_path.read_text())
    # Evidence lives beside items/groups, which an older reader builds from every stored key.
    assert set(data["evidence"]) == {group.id}
    assert set(data["items"][group.patches[0].sha]) == {
        "group", "state", "reason", "created_at", "updated_at", "pantheon_commit"}
    del data["evidence"]
    intake.ledger_path.write_text(json.dumps(data))
    [view] = intake.status()["groups"]
    assert view["conflict_files"] is None and view["checks"] is None


def test_illegal_state_transitions_do_not_mutate_item():
    item = Item("group", State.NEW, "", timestamp(), timestamp())
    with pytest.raises(ValueError, match="Illegal"):
        item.transition(State.TAKEN, "taken", "commit")
    item.transition(State.CONSIDER, "review")
    with pytest.raises(ValueError, match="Pantheon commit"):
        item.transition(State.ADAPTED, "adapt")
    item.transition(State.ADAPTED, "implemented locally", "commit")
    with pytest.raises(ValueError, match="Illegal"):
        item.transition(State.SKIPPED, "skip")
    assert item.state == State.ADAPTED and item.pantheon_commit == "commit"


def test_weekly_registration_is_local_silent_and_idempotent(fork, monkeypatch):
    from cron.jobs import get_job

    intake, _, _ = fork
    monkeypatch.setenv("HERMES_HOME", str(intake.directory.parent))
    job_id = register_weekly(intake)
    assert register_weekly(intake) == job_id
    job = get_job(job_id)
    assert job["schedule"]["expr"] == JOB_SCHEDULE
    assert job["timezone"] == JOB_ZONE
    assert job["deliver"] == "local" and job["no_agent"]


def test_take_retry_recovers_the_local_branch_after_a_ledger_write_failure(fork, monkeypatch):
    from hermes_cli.upstream.ledger import Ledger

    intake, remote, _ = fork
    sha = commit(remote, "shared.txt", "patch\n", "fix: repair shared bug")
    [group] = intake.scan(use_llm=False)
    save = Ledger.save

    def fail_final_write(ledger):
        if ledger.items[sha].state == State.TAKEN:
            raise OSError("Injected interruption before decision write")
        save(ledger)

    with monkeypatch.context() as fault:
        fault.setattr(Ledger, "save", fail_final_write)
        with pytest.raises(OSError, match="Injected interruption"):
            intake.decide(group.id, State.TAKEN)

    assert intake.status()["count"] == 1
    [branch] = list((intake.directory / "takes").iterdir())
    reviewed = git(branch, "rev-parse", "HEAD").stdout.strip()
    assert intake.decide(group.id, State.TAKEN)["groups"][0]["pantheon_commit"] == reviewed
    assert list((intake.directory / "takes").iterdir()) == [branch]


def test_remote_and_checkout_are_read_from_the_owning_profile(fork):
    intake, remote, repo = fork
    home = intake.directory.parent
    home.mkdir()
    (home / "config.yaml").write_text(
        f"upstream:\n  url: {remote}\n  branch: main\n  checkout: {repo}\n", encoding="utf-8"
    )
    commit(remote, "shared.txt", "bugfix\n", "fix: repair shared bug")
    configured = Intake(home=home)
    assert configured.checkout() == repo
    assert configured.target() == (str(remote), "main")
    assert configured.scan(use_llm=False)[0].category == State.RECOMMENDED


def test_upstream_edits_to_pruned_tests_neither_conflict_nor_return(fork):
    """Pantheon deletes low-value tests (pm/pantheon-pruned-tests.txt); upstream keeps editing them.

    A modify/delete conflict on such a file resolves in favor of the deletion, both in the
    scan's dry cherry-pick and on the review branch, and the group is classified by the
    files that still exist here.
    """
    intake, remote, repo = fork
    commit(remote, "tests/test_pruned.py", "def test_old(): pass\n", "Add a test upstream")
    git(repo, "-c", "user.name=Fixture", "-c", "user.email=fixture@local", "pull", "--no-rebase", "--no-edit")
    git(repo, "rm", "-q", "tests/test_pruned.py")
    commit(repo, "pm/pantheon-pruned-tests.txt", "# pruned\ntests/test_pruned.py\n", "Prune a low-value test")
    fix = commit(remote, "tests/test_pruned.py", "def test_old(): assert True\n", "Edit the pruned test")
    commit(remote, "shared.txt", "fixed\n", "Edit the pruned test")  # same topic: one group
    only = commit(remote, "tests/test_pruned.py", "def test_old(): assert 1\n", "test: tighten pruned test")

    groups = intake.scan(use_llm=False)
    assert [(g.title, g.category, g.conflict) for g in groups] == [
        ("Edit the pruned test", State.CONSIDER, False),
        ("test: tighten pruned test", State.CONSIDER, False),
    ]
    assert "pruned" in groups[1].why
    assert git(repo, "status", "--porcelain").stdout == ""

    for group in groups:
        intake.decide(group.id, State.TAKEN)
    for worktree in (intake.directory / "takes").iterdir():
        assert not (worktree / "tests" / "test_pruned.py").exists()
        assert git(worktree, "status", "--porcelain").stdout == ""
        log = git(worktree, "log", "--format=%B", "main..HEAD").stdout
        assert f"(cherry picked from commit {fix})" in log or f"(cherry picked from commit {only})" in log
    taken = git(repo, "branch", "--list", "upstream/*", "--format=%(refname:short)").stdout.split()
    assert len(taken) == 2
    status = intake.status()
    assert status["count"] == 0 and {g["state"] for g in status["groups"]} == {State.TAKEN}


def test_a_real_conflict_next_to_a_pruned_test_is_still_reported(fork):
    intake, remote, repo = fork
    commit(remote, "tests/test_pruned.py", "def test_old(): pass\n", "Add a test upstream")
    git(repo, "-c", "user.name=Fixture", "-c", "user.email=fixture@local", "pull", "--no-rebase", "--no-edit")
    git(repo, "rm", "-q", "tests/test_pruned.py")
    commit(repo, "pm/pantheon-pruned-tests.txt", "tests/test_pruned.py\n", "Prune a low-value test")
    git(remote, "rm", "-q", "overlap.txt")
    commit(remote, "tests/test_pruned.py", "def test_old(): assert True\n", "fix: drop overlap")

    [group] = intake.scan(use_llm=False)
    assert (group.category, group.conflict) == (State.CONFLICTS, True)


def test_take_points_at_new_upstream_tests_for_scoring(fork):
    intake, remote, repo = fork
    commit(repo, "scripts/run_tests.sh", "#!/bin/sh\nexit 0\n", "Fixture test runner")
    commit(remote, "tests/example/test_new_upstream.py", "def test_x(): pass\n", "fix: add a test")
    [group] = intake.scan(use_llm=False)
    reason = intake.decide(group.id, State.TAKEN)["groups"][0]["reason"]
    assert "Adds 1 upstream test file(s)" in reason
    assert "scripts/test_value_audit.py --paths tests/example/test_new_upstream.py" in reason