"""Behaviour of the native desktop's agent loop tools: `lane verify` sizes its checks to the
diff, and `where` finds code from the words of a request."""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPTS = REPO / "apps" / "desktop-gpui" / "scripts"

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="the lane tools are POSIX shell")


def _git(repo: Path, *args: str) -> None:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                   cwd=repo, env=env, check=True, capture_output=True)


@pytest.fixture
def checkout(tmp_path: Path) -> Path:
    app = tmp_path / "apps" / "desktop-gpui"
    for name in ("src/project_board_ui.rs", "src/closed_chats.rs", "src/plugin_render.rs",
                 "src/brand_new_ui.rs", "README.md"):
        (app / name).parent.mkdir(parents=True, exist_ok=True)
        (app / name).write_text("// base\n", encoding="utf-8")
    (tmp_path / "gateway.py").write_text("x = 1\n", encoding="utf-8")
    _git(tmp_path, "init", "-q")
    _git(tmp_path, "add", "-A")
    _git(tmp_path, "commit", "-qm", "base")
    return tmp_path


def _plan(checkout: Path, tmp_path: Path) -> subprocess.CompletedProcess[str]:
    env = dict(os.environ, LANE_ROOT=str(checkout), XDG_CACHE_HOME=str(tmp_path / "cache"),
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    return subprocess.run(["bash", str(SCRIPTS / "lane"), "verify", "--plan"], env=env,
                          capture_output=True, text=True, timeout=30, check=False)


def _edit(checkout: Path, name: str) -> None:
    (checkout / name).write_text("// changed\n", encoding="utf-8")


def test_a_board_ui_edit_runs_the_unit_suite_and_only_the_board_journey(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/project_board_ui.rs")
    plan = _plan(checkout, tmp_path)
    assert plan.returncode == 0, plan.stderr
    assert plan.stdout.split("\n")[:-1] == ["check", "test", "accept PARITY_PROJECT_BOARD_ONLY=1"]


def test_a_logic_edit_runs_no_ui_journey(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/closed_chats.rs")
    assert _plan(checkout, tmp_path).stdout.split() == ["check", "test"]


def test_edits_to_two_surfaces_run_both_journeys_once(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/project_board_ui.rs")
    _edit(checkout, "apps/desktop-gpui/src/plugin_render.rs")
    (checkout / "apps/desktop-gpui/src/project_board_state.rs").write_text("// new\n", encoding="utf-8")
    lines = _plan(checkout, tmp_path).stdout.strip().split("\n")
    assert lines[:2] == ["check", "test"]
    assert sorted(lines[2:]) == ["accept PARITY_PLUGIN_FOCUS=1", "accept PARITY_PROJECT_BOARD_ONLY=1"]


def test_a_change_outside_the_app_needs_no_native_checks(checkout: Path, tmp_path: Path):
    _edit(checkout, "gateway.py")
    _edit(checkout, "apps/desktop-gpui/README.md")
    plan = _plan(checkout, tmp_path)
    assert plan.returncode == 0
    assert "no checks needed" in plan.stdout


def test_a_ui_file_with_no_journey_says_where_to_register_one(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/brand_new_ui.rs")
    plan = _plan(checkout, tmp_path)
    assert plan.stdout.split() == ["check", "test"]
    assert "src/brand_new_ui.rs" in plan.stderr and "scripts/journeys" in plan.stderr


def test_every_journey_in_the_table_is_one_the_driver_runs():
    driver = "\n".join(p.read_text(encoding="utf-8") for p in SCRIPTS.glob("*.py"))
    for line in (SCRIPTS / "journeys").read_text(encoding="utf-8").splitlines():
        if line.strip() and not line.startswith("#"):
            flag = line.split()[1].split("=")[0]
            assert flag in driver, f"{flag} is not read by any acceptance script"


def _where(root: Path, *words: str) -> list[str]:
    run = subprocess.run([sys.executable, str(SCRIPTS / "where"), "--root", str(root), "--top", "1", *words],
                         capture_output=True, text=True, timeout=30, check=False)
    assert run.returncode == 0, run.stdout + run.stderr
    return run.stdout.split()


def test_where_finds_a_function_from_the_words_of_a_request(tmp_path: Path):
    src = tmp_path / "src"
    src.mkdir()
    (src / "project_board_ui.rs").write_text(
        "fn board_header() {}\n\n/// The menu that switches projects.\nfn board_picker_menu() { scrim(); }\n", encoding="utf-8")
    (src / "editor.rs").write_text("fn caret() {}\n\nfn selection() {}\n", encoding="utf-8")
    assert _where(tmp_path, "the Kanban project picker dropdown is hard to read")[:2] == [
        "src/project_board_ui.rs:3", "board_picker_menu"]


def test_where_says_how_to_teach_it_a_word_it_does_not_know(tmp_path: Path):
    (tmp_path / "src").mkdir()
    (tmp_path / "src" / "editor.rs").write_text("fn caret() {}\n", encoding="utf-8")
    run = subprocess.run([sys.executable, str(SCRIPTS / "where"), "--root", str(tmp_path), "zeppelin"],
                         capture_output=True, text=True, timeout=30, check=False)
    assert run.returncode == 1
    assert "where-words" in run.stdout


def test_a_journey_filter_left_in_the_environment_is_refused_with_the_command_to_run(checkout: Path, tmp_path: Path):
    env = dict(os.environ, LANE_ROOT=str(checkout), XDG_CACHE_HOME=str(tmp_path / "cache"),
               PARITY_PROJECT_BOARD_ONLY="1")
    run = subprocess.run(["bash", str(SCRIPTS / "lane"), "accept"], env=env, capture_output=True, text=True,
                         timeout=30, check=False)
    assert run.returncode == 2
    assert "lane accept PARITY_PROJECT_BOARD_ONLY=1" in run.stderr
