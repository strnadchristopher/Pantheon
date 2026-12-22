"""Projects found by nickname, and where they live on each machine (hermes_cli/project_places)."""

from __future__ import annotations

import argparse
import json
import sqlite3

import pytest

from hermes_cli import project_places as places, projects_cmd, projects_db as pdb
from tools import project_tools


@pytest.fixture
def conn():
    with pdb.connect_closing() as c:
        yield c


def _run(*argv: str) -> int:
    parser = argparse.ArgumentParser()
    projects_cmd.build_parser(parser.add_subparsers(dest="command"))
    return projects_cmd.projects_command(parser.parse_args(["project", *argv]))


def test_an_existing_database_gains_the_tables_and_keeps_its_projects(tmp_path):
    path = tmp_path / "old.db"
    old = sqlite3.connect(path)
    old.executescript(
        "CREATE TABLE projects (id TEXT PRIMARY KEY, slug TEXT NOT NULL UNIQUE, name TEXT NOT NULL, description TEXT,"
        " created_at INTEGER NOT NULL, archived INTEGER NOT NULL DEFAULT 0);"
        "INSERT INTO projects VALUES ('p_1', 'game', 'Game', NULL, 1, 0);")
    old.close()
    with pdb.connect_closing(path) as conn:
        places.add_alias(conn, "p_1", "launcher")
        places.set_location(conn, "p_1", "archie", "/srv/game")
        assert places.by_alias(conn, "LAUNCHER").name == "Game"


def test_two_projects_cannot_share_a_name(conn):
    game = pdb.create_project(conn, name="Game")
    tool = pdb.create_project(conn, name="Tool")
    places.add_alias(conn, game, "Vodka")
    places.add_alias(conn, game, "vodka")  # saying it again is not a second alias
    assert places.aliases(conn) == {game: ["Vodka"]}
    for taken in ("VODKA", "game"):
        with pytest.raises(ValueError, match="already names project 'game'"):
            places.add_alias(conn, tool, taken)
    assert places.remove_alias(conn, tool, "vodka") is False
    assert places.remove_alias(conn, game, "vodka") is True
    places.add_alias(conn, tool, "vodka")
    pdb.delete_project(conn, tool)
    assert places.aliases(conn) == {}


def test_a_remote_path_is_never_a_local_one(conn, tmp_path):
    here = tmp_path / "game"
    here.mkdir()
    pid = pdb.create_project(conn, name="Game")
    places.set_location(conn, pid, "Archie", f"{here}/")
    places.set_location(conn, pid, "archie", "~/game")
    assert {loc.path for loc in places.locations(conn)[pid]} == {str(here), "~/game"}
    assert pdb.project_for_path(conn, str(here)) is None
    assert pdb.find_by_primary_path(conn, str(here)) is None
    project = pdb.get_project(conn, pid)
    assert (project.primary_path, project.folders) == (None, [])
    switched = json.loads(project_tools.project_switch("game", task_id="chat"))
    assert (switched["primary_path"], switched["moved"]) == (None, False)


@pytest.mark.parametrize("given, saved", [
    ("https://me:s3cret@github.com/o/r.git", "https://github.com/o/r.git"),
    ("https://ghp_s3cret@github.com/o/r?token=s3cret#s3cret", "https://github.com/o/r"),
    ("ssh://git@host:2222/o/r", "ssh://host:2222/o/r"),
    ("git@github.com:o/r.git", "github.com:o/r.git"),
])
def test_a_remote_is_saved_without_credentials(conn, given, saved):
    pid = pdb.create_project(conn, name="Game")
    assert places.set_location(conn, pid, "archie", "/srv/game", remote=given).remote == saved
    assert places.set_location(conn, pid, "archie", "/srv/game").remote == saved  # seen again, remote not given


def test_a_remote_that_cannot_be_read_is_refused_without_repeating_it(conn):
    pid = pdb.create_project(conn, name="Game")
    with pytest.raises(ValueError) as error:
        places.set_location(conn, pid, "archie", "/srv/game", remote="https://me:s3/cret@github.com/o/r")
    assert "s3" not in str(error.value)
    assert places.locations(conn) == {}


def test_find_prints_the_places_of_a_project_known_by_another_name(capsys):
    assert _run("create", "GTA VI", "--description", "the open world launcher") == 0
    assert _run("create", "Payments") == 0
    assert _run("alias", "gta-vi", "Vodka-RDNA") == 0
    assert _run("locate", "gta-vi", "archie", "/srv/vodka", "--remote", "https://t0ken@github.com/o/vodka") == 0
    capsys.readouterr()
    for words in (["vodka-rdna"], ["Vodka"], ["gta"], ["open", "launcher"]):
        assert _run("find", *words) == 0
        out = capsys.readouterr().out
        assert out.startswith("GTA VI  [gta-vi]  also: Vodka-RDNA\n")
        assert "archie:/srv/vodka  https://github.com/o/vodka  verified 20" in out
        assert "Payments" not in out
    assert _run("find", "vodak") == 1
    assert capsys.readouterr().out.startswith("No project matches 'vodak'. Closest:\nGTA VI")
    assert _run("locate", "gta-vi", "archie", "/srv/vodka", "--remove") == 0
    assert _run("locate", "gta-vi", "archie", "/srv/vodka", "--remove") == 1
    assert _run("alias", "gta-vi", "vodka-rdna", "--remove") == 0
    capsys.readouterr()
    assert _run("find", "vodka") == 1


def test_the_project_tool_resolves_an_alias_and_lists_where_projects_live(conn, tmp_path):
    pid = pdb.create_project(conn, name="Game", folders=[str(tmp_path)])
    places.add_alias(conn, pid, "Vodka")
    places.set_location(conn, pid, "archie", "/srv/game")
    assert json.loads(project_tools.project_switch("vodka"))["id"] == pid
    (listed,) = json.loads(project_tools.project_list())["projects"]
    assert listed["aliases"] == ["Vodka"]
    assert [(loc["host"], loc["path"]) for loc in listed["locations"]] == [("archie", "/srv/game")]
