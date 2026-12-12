"""``project_for_path`` sorts a path into its project: exact folder, subdirectory, symlinked spelling and
linked ``git worktree`` checkouts (the layouts Pantheon work actually runs in)."""

from __future__ import annotations

import pytest

from hermes_cli import projects_db as pdb


@pytest.fixture
def conn(tmp_path):
    c = pdb.connect(db_path=tmp_path / "projects.db")
    try:
        yield c
    finally:
        c.close()


def linked_worktree(repo, wt, name):
    """A `git worktree add` checkout laid out on disk (.git file -> <repo>/.git/worktrees/<name>)."""
    admin = repo / ".git" / "worktrees" / name
    admin.mkdir(parents=True)
    (admin / "commondir").write_text("../..\n")
    wt.mkdir(parents=True)
    (wt / ".git").write_text(f"gitdir: {admin}\n")


def test_project_for_path_resolves_exact_subdir_worktree_and_no_match(conn, tmp_path):
    repo = tmp_path / "GitHub" / "Pantheon"
    (repo / ".git").mkdir(parents=True)
    (repo / "apps" / "desktop-gpui").mkdir(parents=True)
    pid = pdb.create_project(conn, name="Pantheon", folders=[str(repo)])
    pdb.create_project(conn, name="Other", folders=[str(tmp_path / "Other")])
    task = tmp_path / "GitHub" / ".worktrees" / "Pantheon" / "task-1"
    named = tmp_path / "GitHub" / "Pantheon-worktrees" / "feature"
    linked_worktree(repo, task, "task-1")
    linked_worktree(repo, named, "feature")
    (task / "apps" / "desktop-gpui").mkdir(parents=True)

    assert pdb.project_for_path(conn, str(repo)).id == pid  # exact
    assert pdb.project_for_path(conn, str(repo) + "/").id == pid  # trailing slash
    assert pdb.project_for_path(conn, str(repo / "apps" / "desktop-gpui")).id == pid  # subdirectory
    assert pdb.project_for_path(conn, str(task)).id == pid  # linked worktree root
    assert pdb.project_for_path(conn, str(task / "apps" / "desktop-gpui")).id == pid  # subdir of a worktree
    assert pdb.project_for_path(conn, str(named)).id == pid  # second worktree layout
    link = tmp_path / "link"
    link.symlink_to(repo)
    assert pdb.project_for_path(conn, str(link / "apps")).id == pid  # symlinked spelling

    assert pdb.project_for_path(conn, str(tmp_path / "elsewhere")) is None  # no match
    assert pdb.project_for_path(conn, "") is None
    plain = tmp_path / "scratch"
    (plain / ".git").mkdir(parents=True)
    assert pdb.project_for_path(conn, str(plain)) is None  # a plain repo is not a worktree of anything
    foreign, foreign_wt = tmp_path / "foreign-repo", tmp_path / "foreign-wt"
    (foreign / ".git").mkdir(parents=True)
    linked_worktree(foreign, foreign_wt, "x")
    assert pdb.project_for_path(conn, str(foreign_wt)) is None  # worktree of an unowned repo


def test_archived_project_does_not_own_its_worktrees(conn, tmp_path):
    repo = tmp_path / "Repo"
    (repo / ".git").mkdir(parents=True)
    wt = tmp_path / "wt"
    linked_worktree(repo, wt, "wt")
    pid = pdb.create_project(conn, name="Repo", folders=[str(repo)])
    pdb.archive_project(conn, pid)
    assert pdb.project_for_path(conn, str(wt)) is None
    pdb.restore_project(conn, pid)
    assert pdb.project_for_path(conn, str(wt)).id == pid
