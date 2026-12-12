"""Upstream intake keeps the paths Pantheon removed (the Electron client) out, with real git repos.

The fixture is a scratch "upstream" with an Electron app beside shared code, and a Pantheon clone
that deleted the app, moved one of its fonts into the native client and listed both in
pm/pantheon-removed-paths.txt. Upstream then keeps working on the app the way it does every week.
"""

from pathlib import Path

import pytest

from hermes_cli.upstream.intake import Intake, git
from hermes_cli.upstream.ledger import State
from hermes_cli.upstream.removed import RemovedPaths

FONT = "apps/desktop/src/fonts/Face.ttf"
MOVED_FONT = "apps/desktop-gpui/assets/fonts/Face.ttf"
REMOVED = f"""# Electron client, removed by Pantheon
apps/desktop/
hermes_cli/main_desktop.py
{FONT} -> {MOVED_FONT}
"""


def write(repo: Path, path: str, content: bytes | str) -> None:
    file = repo / path
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_bytes(content if isinstance(content, bytes) else content.encode())


def commit(repo: Path, files: dict[str, bytes | str | None], title: str) -> str:
    for path, content in files.items():
        if content is None:
            git(repo, "rm", "-q", "-r", "--", path)
        else:
            write(repo, path, content)
            git(repo, "add", "--", path)
    git(repo, "-c", "user.name=Fixture", "-c", "user.email=fixture@local", "commit", "-q", "-m", title)
    return git(repo, "rev-parse", "HEAD").stdout.strip()


def pick_log(worktree: Path) -> str:
    return git(worktree, "log", "--format=%B", "main..HEAD").stdout


@pytest.fixture
def fork(tmp_path):
    remote = tmp_path / "remote"
    remote.mkdir()
    git(remote, "init", "-q", "-b", "main")
    commit(remote, {
        "apps/desktop/src/app.ts": "export const app = 1\n",
        "apps/desktop/package.json": "{}\n",
        FONT: b"\x00\x01font-v1",
        "apps/shared/contract.ts": "export const version = 1\n",
        "hermes_cli/main_desktop.py": "def cmd_gui(): pass\n",
        "gateway/server.py": "PORT = 1\n",
        "overlap.txt": "shared\n",
    }, "Initial commit")
    repo = tmp_path / "pantheon"
    git(tmp_path, "clone", "-q", str(remote), str(repo))
    (repo / MOVED_FONT).parent.mkdir(parents=True)
    git(repo, "mv", FONT, MOVED_FONT)
    commit(repo, {"apps/desktop": None, "hermes_cli/main_desktop.py": None,
                  "pm/pantheon-removed-paths.txt": REMOVED}, "Remove the Electron client")
    commit(repo, {"overlap.txt": "Pantheon\n"}, "Maintain local edit")
    return Intake(home=tmp_path / "home", repo=repo, url=str(remote)), remote, repo


def test_removed_paths_file_parses_prefixes_files_and_moves(tmp_path):
    write(tmp_path, "pm/pantheon-removed-paths.txt", REMOVED)
    removed = RemovedPaths.load(tmp_path)
    assert removed.matches("apps/desktop/src/new.ts")
    assert removed.matches("hermes_cli/main_desktop.py")
    assert not removed.matches("apps/desktop-gpui/src/main.rs")
    assert not removed.matches("apps/shared/contract.ts")
    assert removed.moved == {FONT: MOVED_FONT}
    assert not RemovedPaths.load(tmp_path / "missing")


def test_upstream_cannot_add_workflows_alongside_pantheon_release(fork):
    intake, remote, repo = fork
    manifest = "pm/pantheon-removed-paths.txt"
    release = ".github/workflows/fork-release.yml"
    policy = (Path(__file__).resolve().parents[2] / manifest).read_bytes()
    commit(repo, {manifest: policy, release: "name: Pantheon\n"}, "Keep Pantheon release")
    commit(remote, {
        ".github/workflows/new-upstream.yaml": "name: New\n",
        ".github/workflows/plugin-catalog-review-relay.yml": "name: Relay\n",
        "gateway/server.py": "PORT = 3\n",
    }, "fix: change server port and add upstream automation")
    [group] = intake.scan(use_llm=False)
    assert not group.conflict
    intake.decide(group.id, State.TAKEN)
    [worktree] = (intake.directory / "takes").iterdir()
    assert git(worktree, "ls-files", ".github/workflows").stdout.splitlines() == [release]
    assert (worktree / release).read_bytes() == b"name: Pantheon\n"
    assert (worktree / "gateway/server.py").read_bytes() == b"PORT = 3\n"
    assert git(worktree, "status", "--porcelain").stdout == ""


def test_weekly_upstream_work_on_the_removed_client_stays_out(fork):
    intake, remote, repo = fork
    edit = commit(remote, {"apps/desktop/src/app.ts": "export const app = 2\n"}, "Edit the Electron app")
    # A new face beside the moved one: git's directory-rename detection would file it under the
    # native client's fonts (apps/desktop/src/fonts/ "renamed" to apps/desktop-gpui/assets/fonts/).
    new = commit(remote, {"apps/desktop/src/brand-new.ts": "export const fresh = true\n",
                          "apps/desktop/src/fonts/Other.ttf": b"other-face"},
                 "Add a file to the Electron app")
    font = commit(remote, {FONT: b"\x00\x01font-v2"}, "Refresh the bundled face")
    mixed = commit(remote, {
        "apps/desktop/src/app.ts": "export const app = 3\n",
        "apps/desktop/src/another-new.ts": "export const other = 1\n",
        "apps/shared/contract.ts": "export const version = 2\n",
        "gateway/server.py": "PORT = 2\n",
        "hermes_cli/main_desktop.py": "def cmd_gui(): return 1\n",
    }, "fix: carry a contract change to every client")

    groups = {group.title: group for group in intake.scan(use_llm=False)}
    assert git(repo, "status", "--porcelain").stdout == ""
    for title in ("Edit the Electron app", "Add a file to the Electron app"):
        assert (groups[title].category, groups[title].conflict) == (State.CONSIDER, False)
        assert "removed" in groups[title].why
    # The moved font is Pantheon's file now: never auto-skipped, never a conflict.
    assert groups["Refresh the bundled face"].conflict is False
    assert "removed" not in groups["Refresh the bundled face"].why
    assert (groups["fix: carry a contract change to every client"].category,
            groups["fix: carry a contract change to every client"].conflict) == (State.RECOMMENDED, False)

    for group in groups.values():
        intake.decide(group.id, State.TAKEN)
    worktrees = {pick_log(w): w for w in (intake.directory / "takes").iterdir()}
    assert len(worktrees) == 4
    for log, worktree in worktrees.items():
        assert git(worktree, "status", "--porcelain").stdout == ""
        assert not (worktree / "apps/desktop").exists()
        assert not (worktree / "hermes_cli/main_desktop.py").exists()
        tracked = git(worktree, "ls-files").stdout.split()
        assert not [path for path in tracked if path.startswith("apps/desktop/")]
        assert sorted(path for path in tracked if path.startswith("apps/desktop-gpui/")) == [MOVED_FONT]
        if f"(cherry picked from commit {font})" in log:
            assert (worktree / MOVED_FONT).read_bytes() == b"\x00\x01font-v2"
        if f"(cherry picked from commit {mixed})" in log:
            assert (worktree / "apps/shared/contract.ts").read_text() == "export const version = 2\n"
            assert (worktree / "gateway/server.py").read_text() == "PORT = 2\n"
            assert (worktree / "overlap.txt").read_text() == "Pantheon\n"
    logs = "".join(worktrees)
    for sha in (edit, new, font, mixed):
        assert f"(cherry picked from commit {sha})" in logs
    assert {g["state"] for g in intake.status()["groups"]} == {State.TAKEN}


def test_moved_file_without_rename_detection_still_lands_at_its_new_home(fork):
    """Pantheon's copy differs from upstream's base, so git sees a modify/delete, not a rename."""
    intake, remote, repo = fork
    commit(repo, {MOVED_FONT: b"pantheon-tuned"}, "Tune the moved face")
    commit(remote, {FONT: b"\x00\x01font-v3"}, "Refresh the bundled face again")
    [group] = intake.scan(use_llm=False)
    assert group.conflict is False
    intake.decide(group.id, State.TAKEN)
    [worktree] = list((intake.directory / "takes").iterdir())
    assert (worktree / MOVED_FONT).read_bytes() == b"\x00\x01font-v3"
    assert not (worktree / FONT).exists()
    assert git(worktree, "status", "--porcelain").stdout == ""


def test_a_real_conflict_beside_removed_paths_is_still_reported(fork):
    intake, remote, repo = fork
    commit(remote, {"apps/desktop/src/app.ts": "export const app = 9\n", "overlap.txt": "upstream\n"},
           "fix: edit both")
    [group] = intake.scan(use_llm=False)
    assert (group.category, group.conflict) == (State.CONFLICTS, True)
    assert git(repo, "status", "--porcelain").stdout == ""


def test_repository_lists_every_removed_electron_path_and_none_came_back():
    root = Path(__file__).resolve().parents[2]
    removed = RemovedPaths.load(root)
    for path in ("apps/desktop/", "apps/bootstrap-installer/", "tools/gpui-parity/"):
        assert path in removed.prefixes
    tracked = git(root, "ls-files", "-z").stdout.split("\0")
    assert not [path for path in tracked if path and removed.matches(path)]
    for old, new in removed.moved.items():
        assert (root / new).is_file(), f"{old} moved to {new}, which is missing"
