"""Behaviour of the native desktop's agent loop tools: `lane verify` sizes its checks to the
diff, and `where` finds code from the words of a request."""

from __future__ import annotations

import os
import re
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
    assert lines[2:] == [
        "accept PARITY_PANE_PASTE=1",  # plugin_render.rs also draws the pasted-pane preview
        "accept PARITY_PLUGIN_FOCUS=1",
        "accept PARITY_PROJECT_BOARD_ONLY=1",
    ]


def test_a_change_outside_the_app_needs_no_native_checks(checkout: Path, tmp_path: Path):
    _edit(checkout, "gateway.py")
    _edit(checkout, "apps/desktop-gpui/README.md")
    plan = _plan(checkout, tmp_path)
    assert plan.returncode == 0
    assert "no checks needed" in plan.stdout


def test_a_file_with_no_recorded_proof_fails_verify_and_says_where_to_classify_it(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/brand_new_ui.rs")
    plan = _plan(checkout, tmp_path)
    assert plan.returncode == 3
    assert plan.stdout == ""  # no partial plan that could be run and read as a pass
    assert "src/brand_new_ui.rs" in plan.stderr and "apps/desktop-gpui/scripts/journeys" in plan.stderr
    for proof in ("PARITY_", "full", "logic"):
        assert proof in plan.stderr


def test_a_new_file_named_like_a_mapped_one_is_still_unclassified(checkout: Path, tmp_path: Path):
    (checkout / "apps/desktop-gpui/src/project_board_brand_new.rs").write_text("// new\n", encoding="utf-8")
    plan = _plan(checkout, tmp_path)
    assert plan.returncode == 3
    assert "src/project_board_brand_new.rs" in plan.stderr


def test_a_shared_ui_file_runs_the_whole_journey(checkout: Path, tmp_path: Path):
    (checkout / "apps/desktop-gpui/src/workspace.rs").write_text("// new\n", encoding="utf-8")
    _edit(checkout, "apps/desktop-gpui/src/project_board_ui.rs")
    assert _plan(checkout, tmp_path).stdout.split("\n")[:-1] == ["check", "test", "accept"]


def test_a_deleted_file_is_proven_the_way_it_was_classified(checkout: Path, tmp_path: Path):
    (checkout / "apps/desktop-gpui/src/project_board_ui.rs").unlink()
    (checkout / "apps/desktop-gpui/src/closed_chats.rs").unlink()
    plan = _plan(checkout, tmp_path)
    assert plan.returncode == 0, plan.stderr
    assert plan.stdout.split("\n")[:-1] == ["check", "test", "accept PARITY_PROJECT_BOARD_ONLY=1"]


def test_work_already_committed_on_the_branch_is_still_planned(checkout: Path, tmp_path: Path):
    _git(checkout, "update-ref", "refs/remotes/origin/beta", "HEAD")
    _edit(checkout, "apps/desktop-gpui/src/project_board_ui.rs")
    _git(checkout, "commit", "-qam", "board work")
    # Sitting on a scratch branch of the remote does not make it proven.
    _git(checkout, "update-ref", "refs/remotes/origin/scratch/wip", "HEAD")
    plan = _plan(checkout, tmp_path)
    assert plan.stdout.split("\n")[:-1] == ["check", "test", "accept PARITY_PROJECT_BOARD_ONLY=1"]
    # --base narrows it to what changed since a commit of the caller's choosing.
    env = dict(os.environ, LANE_ROOT=str(checkout), XDG_CACHE_HOME=str(tmp_path / "cache"))
    narrowed = subprocess.run(["bash", str(SCRIPTS / "lane"), "verify", "--plan", "--base", "HEAD"], env=env,
                              capture_output=True, text=True, timeout=30, check=False)
    assert narrowed.returncode == 0 and "no checks needed" in narrowed.stdout


def _table() -> list[tuple[str, str]]:
    lines = (SCRIPTS / "journeys").read_text(encoding="utf-8").splitlines()
    return [tuple(line.split()) for line in lines if line.strip() and not line.startswith("#")]  # type: ignore[misc]


def _tracked_sources() -> list[str]:
    out = subprocess.run(["git", "ls-files", "--", "apps/desktop-gpui/src"], cwd=REPO, capture_output=True,
                         text=True, check=False)
    if out.returncode != 0 or not out.stdout.strip():
        pytest.skip("not a git checkout")
    return [line.removeprefix("apps/desktop-gpui/") for line in out.stdout.split()]


def test_every_source_file_is_classified():
    sources = _tracked_sources()
    env = dict(os.environ, LANE_ROOT=str(REPO))
    run = subprocess.run(["bash", str(SCRIPTS / "lane"), "journeys"], env=env, capture_output=True, text=True,
                         timeout=60, check=False)
    assert run.returncode == 0, run.stderr
    classified = dict(line.split("\t") for line in run.stdout.splitlines())
    assert sorted(classified) == sorted(sources)
    # Each one by its own exact row, never by a pattern that happens to cover its name.
    exact = {path for path, _ in _table()}
    assert [path for path in sources if path not in exact] == []


def test_the_table_names_no_source_file_that_is_gone():
    sources = set(_tracked_sources())
    assert [path for path, _ in _table() if path.startswith("src/") and path not in sources] == []


def test_logic_only_is_claimed_one_exact_file_at_a_time():
    for path, proof in _table():
        if proof == "logic":
            assert path.startswith("src/") and not set(path) & set("*?["), f"{path}: logic takes an exact path"


def test_every_journey_in_the_table_is_one_the_driver_runs():
    driver = "\n".join(p.read_text(encoding="utf-8") for p in SCRIPTS.glob("*.py"))
    for path, proof in _table():
        if proof in ("logic", "full"):
            continue
        flags = proof.split(",")
        assert 1 <= len(flags) <= 3, f"{path}: more than three journeys share it, so it is `full`"
        for flag in flags:
            name, _, value = flag.partition("=")
            assert name.startswith("PARITY_") and value, f"{path}: {flag} is not PARITY_<NAME>=<value>"
            assert re.search(rf"""["']{name}["']""", driver), f"{name} is not read by any acceptance script"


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


def test_where_reads_a_two_word_phrase_as_a_phrase(tmp_path: Path):
    """`settings page = settings ui` is about the settings page. A request that says "Page 1 of 3"
    is not, and used to be pulled to the settings code by the single word "page"."""
    (tmp_path / "src").mkdir()
    (tmp_path / "src" / "settings_ui.rs").write_text(
        "fn settings_ui() {\n    // the settings ui: one page per group of settings\n}\n", encoding="utf-8")
    (tmp_path / "src" / "table.rs").write_text(
        'fn page_label() {\n    let text = "Page 1 of 3";\n}\n', encoding="utf-8")
    assert _where(tmp_path, "Page 1 of 3 label is cut off")[0].startswith("src/table.rs")
    assert _where(tmp_path, "the settings page is cramped")[0].startswith("src/settings_ui.rs")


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


_FAKE_SSH = """#!/bin/sh
while [ $# -gt 0 ]; do case "$1" in -o) shift 2;; -*) shift;; *) break;; esac; done
echo "$1" >>"$SSH_ASKED"
cat >/dev/null
case " $SSH_ANSWERS " in *" $1 "*) echo "0.50 8";; *) exit 255;; esac
"""


def _lane_with_machines(checkout: Path, tmp_path: Path, command: str, answers: str) -> tuple[subprocess.CompletedProcess[str], list[str]]:
    """Run `lane <command>` with `ssh` and `rsync` replaced, so no machine is contacted; return
    the run and the machines it asked, in order."""
    fakes = tmp_path / "fakes"
    fakes.mkdir(exist_ok=True)
    (fakes / "ssh").write_text(_FAKE_SSH, encoding="utf-8")
    (fakes / "rsync").write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    for fake in fakes.iterdir():
        fake.chmod(0o755)
    asked = tmp_path / "asked"
    asked.write_text("", encoding="utf-8")
    env = dict(os.environ, LANE_ROOT=str(checkout), XDG_CACHE_HOME=str(tmp_path / "cache"),
               PATH=f"{fakes}{os.pathsep}{os.environ['PATH']}", SSH_ASKED=str(asked), SSH_ANSWERS=answers)
    env.pop("LANE_HOST", None)
    run = subprocess.run(["bash", str(SCRIPTS / "lane"), command], env=env, capture_output=True, text=True,
                         timeout=30, check=False)
    return run, asked.read_text(encoding="utf-8").split()


def test_a_machine_that_did_not_answer_is_not_asked_again_by_the_next_run(checkout: Path, tmp_path: Path):
    first, asked_first = _lane_with_machines(checkout, tmp_path, "check", "archie")
    second, asked_second = _lane_with_machines(checkout, tmp_path, "check", "archie")
    assert (first.returncode, second.returncode) == (0, 0), first.stderr + second.stderr
    assert "ideapad" in asked_first and "archie" in asked_first
    assert "ideapad" not in asked_second and "archie" in asked_second


def test_a_machine_that_did_not_answer_is_asked_again_when_no_other_machine_answers(checkout: Path, tmp_path: Path):
    nobody, _ = _lane_with_machines(checkout, tmp_path, "check", "")
    assert nobody.returncode == 2 and "no reachable machine" in nobody.stderr
    back, asked = _lane_with_machines(checkout, tmp_path, "check", "ideapad")
    assert back.returncode == 0, back.stderr
    assert "ideapad" in asked


def test_lane_hosts_asks_every_machine_whatever_the_last_run_found(checkout: Path, tmp_path: Path):
    _lane_with_machines(checkout, tmp_path, "check", "archie")
    hosts, asked = _lane_with_machines(checkout, tmp_path, "hosts", "archie ideapad")
    assert hosts.returncode == 0, hosts.stderr
    assert "ideapad" in asked and "ideapad" in hosts.stdout and "picked:" in hosts.stdout

