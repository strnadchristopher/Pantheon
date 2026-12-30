"""Behaviour of the native desktop's agent loop tools: `lane verify` sizes its checks to the
diff, and `where` finds code from the words of a request."""

from __future__ import annotations

import os
import re
import subprocess
import sys
import time
from importlib import import_module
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
    for name in ("src/project_board_ui.rs", "src/closed_chats.rs", "src/voice_settings.rs",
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


def _accepts(*paths: str) -> list[str]:
    """The journeys the table records for these files, each once, as `lane verify` plans them."""
    table = dict(_table())
    return sorted({f"accept {flag}" for path in paths for flag in table[path].split(",")})


def _edit(checkout: Path, name: str) -> None:
    (checkout / name).write_text("// changed\n", encoding="utf-8")


def test_a_board_ui_edit_runs_the_unit_suite_and_only_the_board_journeys(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/project_board_ui.rs")
    plan = _plan(checkout, tmp_path)
    assert plan.returncode == 0, plan.stderr
    assert plan.stdout.split("\n")[:-1] == ["check", "test", *_accepts("src/project_board_ui.rs")]


def test_a_logic_edit_runs_no_ui_journey(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/closed_chats.rs")
    assert _plan(checkout, tmp_path).stdout.split() == ["check", "test"]


def test_edits_to_two_surfaces_run_both_journeys_once(checkout: Path, tmp_path: Path):
    _edit(checkout, "apps/desktop-gpui/src/project_board_ui.rs")
    _edit(checkout, "apps/desktop-gpui/src/voice_settings.rs")
    (checkout / "apps/desktop-gpui/src/project_board_state.rs").write_text("// new\n", encoding="utf-8")
    lines = _plan(checkout, tmp_path).stdout.strip().split("\n")
    assert lines == ["check", "test", *_accepts(
        "src/project_board_ui.rs", "src/project_board_state.rs", "src/voice_settings.rs")]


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
    assert plan.stdout.split("\n")[:-1] == ["check", "test", *_accepts("src/project_board_ui.rs")]


def test_work_already_committed_on_the_branch_is_still_planned(checkout: Path, tmp_path: Path):
    _git(checkout, "update-ref", "refs/remotes/origin/beta", "HEAD")
    _edit(checkout, "apps/desktop-gpui/src/project_board_ui.rs")
    _git(checkout, "commit", "-qam", "board work")
    # Sitting on a scratch branch of the remote does not make it proven.
    _git(checkout, "update-ref", "refs/remotes/origin/scratch/wip", "HEAD")
    plan = _plan(checkout, tmp_path)
    assert plan.stdout.split("\n")[:-1] == ["check", "test", *_accepts("src/project_board_ui.rs")]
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
            assert not set(path) & set("*?["), f"{path}: logic takes an exact path"
            assert path.startswith(("src/", "scripts/test_")) or path == "scripts/real_pair_acceptance.py", path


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


def _lane_with_machines(checkout: Path, tmp_path: Path, command: str, answers: str,
                        scheduler: str = "", script: str = "lane",
                        **extra: str) -> tuple[subprocess.CompletedProcess[str], list[str]]:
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
    machines = tmp_path / "build-hosts"
    machines.write_text("archie linux-x86_64\nideapad linux-x86_64\n", encoding="utf-8")
    env["LANE_BUILD_HOSTS"] = str(machines)
    for name in ("LANE_HOST", "LANE_PICKER", "LANE_WAIT"):
        env.pop(name, None)
    # The active release the lane asks for a place: a Python that gives the scripted answer.
    runtime = tmp_path / "runtime"
    python = runtime / "releases" / ("a" * 40) / "venv" / "bin" / "python"
    python.parent.mkdir(parents=True, exist_ok=True)
    (runtime / "active").write_text("a" * 40, encoding="utf-8")
    python.write_text(f'#!/bin/sh\necho "$@" >>"{tmp_path}/scheduler-asked"\n{scheduler}\n', encoding="utf-8")
    python.chmod(0o755)
    env.update(PANTHEON_RUNTIME_ROOT=str(runtime), XDG_CONFIG_HOME=str(tmp_path / "config"))
    run = subprocess.run(["bash", str(SCRIPTS / script), command], env={**env, **extra}, capture_output=True,
                         text=True, timeout=30, check=False)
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


def test_the_scheduler_picks_the_machine_and_no_other_is_asked(checkout: Path, tmp_path: Path):
    run, asked = _lane_with_machines(checkout, tmp_path, "check", "archie ideapad",
                                     'echo "waiting archie: 10 of 10 agents"; echo "placed haiku ideapad"')
    assert run.returncode == 0, run.stderr
    assert set(asked) == {"ideapad"}
    assert "10 of 10 agents" in run.stderr
    assert "gamescope" not in (tmp_path / "scheduler-asked").read_text(encoding="utf-8")


def test_a_journey_asks_for_a_machine_that_can_run_one(checkout: Path, tmp_path: Path):
    _lane_with_machines(checkout, tmp_path, "accept", "archie", 'echo "placed archie archie"')
    assert "--feature gamescope" in (tmp_path / "scheduler-asked").read_text(encoding="utf-8")


def test_no_machine_now_stops_the_lane_and_says_why(checkout: Path, tmp_path: Path):
    run, asked = _lane_with_machines(checkout, tmp_path, "check", "archie", 'echo "none archie: The user is on this computer"')
    assert run.returncode == 2 and "The user is on this computer" in run.stderr
    assert asked == [], "a closed machine is not used behind the scheduler's back"


def test_the_place_is_held_until_the_lane_ends(checkout: Path, tmp_path: Path):
    holder = f'''echo "placed archie archie"; lane=$PPID
while kill -0 $lane 2>/dev/null; do sleep 0.1; done; echo free >"{tmp_path}/released"'''
    run, _ = _lane_with_machines(checkout, tmp_path, "check", "archie", holder)
    assert run.returncode == 0, run.stderr
    end = time.monotonic() + 10
    while not (tmp_path / "released").exists() and time.monotonic() < end:
        time.sleep(0.05)
    assert (tmp_path / "released").exists()


def test_the_lane_picks_for_itself_when_the_scheduler_sees_no_machine(checkout: Path, tmp_path: Path):
    for scheduler in ("echo unseen", "exit 1"):
        run, asked = _lane_with_machines(checkout, tmp_path, "check", "archie", scheduler)
        assert run.returncode == 0 and "archie" in asked, run.stderr


def _old_lane(home: Path) -> Path:
    old = home / ".cache" / "gpui-mvp" / "lanes" / "old"
    old.mkdir(parents=True)
    os.utime(old, (1, 1))
    return old


@pytest.mark.parametrize("listed", [True, False])
def test_old_lanes_are_cleared_only_on_a_listed_machine(checkout: Path, tmp_path: Path, listed: bool):
    """The scheduler may pick a machine where nothing may be deleted. Its half of the lane runs for real here."""
    home, fakes, machines = tmp_path / "home", tmp_path / "bin", tmp_path / "machines"
    old = _old_lane(home)
    fakes.mkdir()
    (fakes / "ssh").write_text(f'''#!/usr/bin/env bash
while [ "$1" != bash ]; do shift; done
case "$*" in *__prepare*) HOME="{home}" exec "$@" ;; esac
''', encoding="utf-8")
    (fakes / "rsync").write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    for fake in fakes.iterdir():
        fake.chmod(0o755)
    machines.write_text("haiku linux-x86_64\n" if listed else "archie linux-x86_64\n", encoding="utf-8")
    env = dict(os.environ, LANE_ROOT=str(checkout), XDG_CACHE_HOME=str(tmp_path / "cache"), LANE_HOST="haiku",
               LANE_BUILD_HOSTS=str(machines), PATH=f"{fakes}{os.pathsep}{os.environ['PATH']}")
    run = subprocess.run(["bash", str(SCRIPTS / "lane"), "check"], env=env, capture_output=True, text=True,
                         timeout=30, check=False)
    assert run.returncode == 0, run.stderr
    assert (home / ".cache" / "gpui-mvp" / "lanes" / checkout.name / "src").is_dir()
    assert old.exists() is not listed


def test_haiku_is_not_a_listed_build_host():
    listed = (SCRIPTS / "build-hosts").read_text(encoding="utf-8").splitlines()
    assert not [line for line in listed if line.startswith(("haiku ", "ideapad "))]


@pytest.fixture
def queue(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    """The scheduler's own queue file, in a home of this test's."""
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "hermes"))
    monkeypatch.delenv("COMPUTE_JOB", raising=False)
    store = import_module("plugins.compute-scheduler.store")
    with store.opened() as db:
        db.execute("UPDATE hosts SET hours='always'")
        db.commit()
        yield store, db


def _say(queue, available: bool) -> None:
    store, db = queue
    store.set_override(db, "archie", time.time(), available=available, until=None, who="t", words="t")
    db.commit()


@pytest.mark.parametrize("way", [{}, {"LANE_PICKER": "load"}, {"LANE_HOST": "archie"}, {"script": "archie.sh"}])
def test_no_way_in_contacts_a_closed_machine(checkout: Path, tmp_path: Path, queue, way: dict[str, str]):
    _say(queue, available=False)
    run, asked = _lane_with_machines(checkout, tmp_path, "check", "archie", **way)
    assert run.returncode == 2 and "archie: closed to agents" in run.stderr, run.stderr
    assert "archie" not in asked


@pytest.mark.parametrize("way", [{}, {"LANE_HOST": "archie"}, {"script": "archie.sh"}])
def test_no_way_in_contacts_a_reserved_machine(checkout: Path, tmp_path: Path, queue, way: dict[str, str]):
    _, db = queue
    now = time.time()
    import_module("plugins.compute-scheduler.reservations").add(
        db, "archie", now, start=now, until=now + 3600, who="Gwen", why="a benchmark")
    db.commit()
    run, asked = _lane_with_machines(checkout, tmp_path, "check", "archie", **way)
    assert run.returncode == 2 and "reserved by Gwen" in run.stderr, run.stderr
    assert "archie" not in asked


def test_an_open_machine_is_used_beside_a_closed_one(checkout: Path, tmp_path: Path, queue):
    _say(queue, available=False)
    run, asked = _lane_with_machines(checkout, tmp_path, "check", "archie ideapad")
    assert run.returncode == 0, run.stderr
    assert set(asked) == {"ideapad"}


def _host_open(**extra: str) -> tuple[int, str]:
    run = subprocess.run([sys.executable, str(SCRIPTS / "host-open"), "archie"], env={**os.environ, **extra},
                         capture_output=True, text=True, timeout=30, check=False)
    return run.returncode, run.stdout + run.stderr


def test_the_users_word_outranks_the_weekly_hours(queue):
    _, db = queue
    other_day = time.strftime("%a", time.localtime(time.time() - 3 * 86400))
    db.execute("UPDATE hosts SET hours=? WHERE name='archie'", (f"{other_day} 02:00-03:00",))
    db.commit()
    assert _host_open()[0] == 1
    _say(queue, available=True)
    assert _host_open() == (0, "")


def test_a_queue_file_from_before_overrides_still_answers(queue):
    _, db = queue
    for table in ("overrides", "pauses", "placements"):
        db.execute(f"DROP TABLE {table}")
    db.commit()
    assert _host_open() == (0, "")


def test_an_exclusive_job_keeps_other_lanes_out_but_not_its_own(queue):
    store, db = queue
    job = store.add(db, title="benchmark", host="archie", command="true", resources="[]", exclusive=1, seconds=60,
                    fallback="wait", state="running")
    db.commit()
    job = job if isinstance(job, str) else job["id"]
    code, why = _host_open()
    assert code == 1 and "to itself" in why
    assert _host_open(COMPUTE_JOB=job) == (0, "")
