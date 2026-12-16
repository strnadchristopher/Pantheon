"""`lane red`: which checks are red on beta too, recorded once and looked up in under a second, and
what `lane verify` does with a failed step that beta fails the same way."""

from __future__ import annotations

import os
import shutil
import stat
import subprocess
import sys
import time
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPTS = REPO / "apps" / "desktop-gpui" / "scripts"
TARGET = "linux-x86_64"

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="the lane tools are POSIX shell")

PLUGIN = "parity_driver.Unavailable: GPUI state did not reach requested values: session"
BOARD = "AssertionError: the card never opened"


def _git(repo: Path, *args: str) -> str:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    run = subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
                         cwd=repo, env=env, check=True, capture_output=True, text=True)
    return run.stdout.strip()


def _script(path: Path, body: str) -> Path:
    path.write_text("#!/usr/bin/env bash\n" + body, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


def _env(tmp_path: Path, **extra: str) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PARITY_", "LANE_", "GIT_"))}
    env.update(XDG_CACHE_HOME=str(tmp_path / "cache"), GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    env.update(extra)
    return env


def _write_table(tmp_path: Path, rows: list[tuple[str, str, str, str]], sha: str = "a" * 10,
                 epoch: int | None = None) -> Path:
    path = tmp_path / "cache" / "pantheon-lane" / f"red-{TARGET}.tsv"
    path.parent.mkdir(parents=True, exist_ok=True)
    epoch = int(time.time()) - 7200 if epoch is None else epoch
    path.write_text("".join(f"{n}\t{s}\t1.0\t{f}\t{sha}\t{epoch}\n" for n, s, _, f in rows), encoding="utf-8")
    return path


def _red(tmp_path: Path, *args: str, cwd: Path | None = None, **env: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run([sys.executable, str(SCRIPTS / "beta-red"), *args], env=_env(tmp_path, **env), cwd=cwd,
                          capture_output=True, text=True, timeout=30, check=False)


@pytest.fixture
def origin(tmp_path: Path) -> Path:
    """A checkout whose origin/beta is one commit ahead of where a table was recorded."""
    bare, work = tmp_path / "origin.git", tmp_path / "work"
    _git(tmp_path, "init", "-q", "--bare", "-b", "beta", str(bare))
    _git(tmp_path, "clone", "-q", str(bare), str(work))
    (work / "f").write_text("1\n", encoding="utf-8")
    _git(work, "add", "-A")
    _git(work, "commit", "-qm", "one")
    _git(work, "branch", "-M", "beta")
    _git(work, "push", "-q", "origin", "beta")
    return work


ROWS = [("check", "green", "", ""), ("test", "green", "", ""),
        ("PARITY_PLUGIN_FOCUS", "red", "", PLUGIN), ("PARITY_STUDIO_ONLY", "flaky", "", BOARD),
        ("PARITY_HOME_ONLY", "green", "", ""), ("full", "red", "", "error[E0308]: mismatched types")]


# ── lookup ───────────────────────────────────────────────────────────────────
def test_a_lookup_lists_the_red_and_flaky_checks_with_how_old_the_record_is(tmp_path: Path, origin: Path):
    sha = _git(origin, "rev-parse", "--short=10", "HEAD")
    _write_table(tmp_path, ROWS, sha=sha)
    t0 = time.perf_counter()
    run = _red(tmp_path, LANE_ROOT=str(origin))
    assert time.perf_counter() - t0 < 1
    assert run.returncode == 0, run.stderr
    lines = run.stdout.splitlines()
    assert lines[:3] == [f"PARITY_PLUGIN_FOCUS\tred\t{PLUGIN}", f"PARITY_STUDIO_ONLY\tflaky\t{BOARD}",
                         "full\tred\terror[E0308]: mismatched types"]
    assert lines[3] == f"recorded at beta {sha}, 2h ago; origin/beta is now {sha} (same)"


def test_a_record_behind_origin_beta_says_how_many_commits_newer_it_is(tmp_path: Path, origin: Path):
    old = _git(origin, "rev-parse", "--short=10", "HEAD")
    (origin / "f").write_text("2\n", encoding="utf-8")
    _git(origin, "commit", "-qam", "two")
    _git(origin, "push", "-q", "origin", "beta")
    new = _git(origin, "rev-parse", "--short=10", "HEAD")
    _write_table(tmp_path, ROWS, sha=old)
    out = _red(tmp_path, LANE_ROOT=str(origin)).stdout.splitlines()[-1]
    assert out == f"recorded at beta {old}, 2h ago; origin/beta is now {new} (1 commits newer)"


def test_no_table_says_how_to_record_one(tmp_path: Path, origin: Path):
    run = _red(tmp_path, LANE_ROOT=str(origin))
    assert run.returncode == 1
    assert "lane red --record" in run.stdout and "background" in run.stdout


@pytest.mark.parametrize("name,code,word", [
    ("PARITY_PLUGIN_FOCUS=1", 0, "red"), ("PARITY_PLUGIN_FOCUS", 0, "red"),
    ("PARITY_STUDIO_ONLY", 0, "flaky"), ("full", 0, "red"), ("FULL", 0, "red"), ("accept", 0, "red"),
    ("check", 1, "green"), ("test", 1, "green"), ("PARITY_HOME_ONLY=1", 1, "green"),
    ("PARITY_NEVER_HEARD_OF", 2, "not recorded"),
])
def test_one_check_by_any_of_its_names_exits_by_what_beta_does(tmp_path: Path, origin: Path, name, code, word):
    _write_table(tmp_path, ROWS)
    t0 = time.perf_counter()
    run = _red(tmp_path, name, LANE_ROOT=str(origin))
    assert time.perf_counter() - t0 < 1
    assert run.returncode == code, run.stdout + run.stderr
    assert len(run.stdout.splitlines()) == 1 and word in run.stdout


def test_lane_red_is_the_same_tool(tmp_path: Path, origin: Path):
    _write_table(tmp_path, ROWS)
    run = subprocess.run(["bash", str(SCRIPTS / "lane"), "red", "PARITY_PLUGIN_FOCUS=1"],
                         env=_env(tmp_path, LANE_ROOT=str(origin)), capture_output=True, text=True, timeout=30,
                         check=False)
    assert run.returncode == 0 and PLUGIN in run.stdout
    assert "lane red" in subprocess.run(["bash", str(SCRIPTS / "lane"), "help"], capture_output=True, text=True,
                                        timeout=30, check=False).stdout


def test_the_failure_line_is_the_last_one_that_names_the_failing_step(tmp_path: Path):
    log = tmp_path / "last.log"
    log.write_text(
        "error[E0001]: first\nwarning: unused\n"
        "lane: step check FAILED in 3.0s\n"
        "Traceback (most recent call last):\n"
        "parity_driver.Unavailable: opened nothing\n"
        "\x1b[0;34m[gamescope] Primary child shut down!\x1b[0m\n"
        "lane: step accept PARITY_A=1 FAILED in 4.0s\n"
        "test x ... FAILED\ntest result: FAILED. 0 passed; 1 failed\n"
        "lane: step test FAILED in 1.0s\n", encoding="utf-8")

    def line(step: str) -> str:
        run = _red(tmp_path, "failure-line", str(log), step)
        assert run.returncode == 0
        return run.stdout.strip()

    assert line("check") == "error[E0001]: first"
    assert line("accept PARITY_A=1") == "parity_driver.Unavailable: opened nothing"
    assert line("test") == "test x ... FAILED"
    assert _red(tmp_path, "failure-line", str(log), "accept").returncode == 1  # that step did not fail


# ── record ───────────────────────────────────────────────────────────────────
@pytest.fixture
def record_env(tmp_path: Path, origin: Path) -> dict[str, str]:
    scripts = tmp_path / "scripts"
    scripts.mkdir()
    shutil.copy(SCRIPTS / "beta-red", scripts / "beta-red")
    (scripts / "journeys").write_text("src/a.rs PARITY_A_ONLY=1,PARITY_B=1\nsrc/b.rs PARITY_A_ONLY=1\n",
                                      encoding="utf-8")
    plan = tmp_path / "plan"
    plan.mkdir()
    # The fake lane: a step named in plan/<name> fails for as many attempts as that file says.
    fake = _script(tmp_path / "fake-lane", f"""
set -u
plan={plan}
[ "$1" = hosts ] && {{ echo "picked: fakehost"; exit 0; }}
echo "$LANE_ROOT $LANE_NAME ${{LANE_HOST:-}} $*" >> {tmp_path}/calls
name="$*"; name="${{name// /_}}"
n=$(cat "$plan/n.$name" 2>/dev/null || echo 0); echo $((n+1)) > "$plan/n.$name"
spec=$(cat "$plan/$name" 2>/dev/null || echo ok)
[ "$spec" = interrupt ] && kill -INT $PPID && kill -TERM $PPID && sleep 5
case "$spec" in
  lane-error) echo "ssh: connect to host archie port 22: refused"; exit 255 ;;
  red-then-ok) [ "$n" = 0 ] || {{ echo "lane: step $1 ok in 1.0s"; exit 0; }} ;;&
  red|red-then-ok) echo "parity_driver.Unavailable: broke $name attempt $n"; echo "lane: step $* FAILED in 1.0s"; exit 1 ;;
esac
echo "lane: step $* ok in 1.0s"
""")
    return _env(tmp_path, LANE_ROOT=str(origin), BETA_RED_LANE=str(fake))


def _record(tmp_path: Path, env: dict[str, str], **kw) -> subprocess.CompletedProcess[str]:
    return subprocess.run([sys.executable, str(tmp_path / "scripts" / "beta-red"), "--record"], env=env,
                          capture_output=True, text=True, timeout=60, check=False, **kw)


def _rows(tmp_path: Path) -> dict[str, list[str]]:
    text = (tmp_path / "cache" / "pantheon-lane" / f"red-{TARGET}.tsv").read_text(encoding="utf-8")
    return {f[0]: f for f in (ln.split("\t") for ln in text.splitlines())}


def test_record_runs_every_check_once_each_and_grades_red_flaky_green_and_lane_errors(tmp_path: Path, record_env):
    (tmp_path / "plan" / "check").write_text("red")  # red and red again
    (tmp_path / "plan" / "accept_PARITY_A_ONLY=1").write_text("red-then-ok")  # red, then green
    (tmp_path / "plan" / "accept_PARITY_B=1").write_text("lane-error")  # lane itself failed
    run = _record(tmp_path, record_env)
    assert run.returncode == 0, run.stderr
    rows = _rows(tmp_path)
    assert list(rows) == ["check", "test", "PARITY_A_ONLY", "PARITY_B", "full"]  # distinct flags, once
    assert rows["check"][1] == "red" and rows["check"][3].startswith("parity_driver.Unavailable: broke check")
    assert rows["PARITY_A_ONLY"][1] == "flaky" and "attempt 0" in rows["PARITY_A_ONLY"][3]
    assert rows["PARITY_B"][1] == "not tested" and "refused" in rows["PARITY_B"][3]
    assert rows["test"][1] == rows["full"][1] == "green" and rows["test"][3] == ""
    sha = _git(Path(record_env["LANE_ROOT"]), "rev-parse", "--short=10", "origin/beta")
    assert {r[4] for r in rows.values()} == {sha} and all(r[5].isdigit() for r in rows.values())
    calls = (tmp_path / "calls").read_text(encoding="utf-8").splitlines()
    worktree = str(tmp_path / "cache" / "pantheon-lane" / "beta-worktree")
    assert all(c.startswith(f"{worktree} beta-red fakehost ") for c in calls)  # beta's sources, one host
    assert [c.split(" ", 3)[3] for c in calls].count("check") == 2  # retried once
    assert [c.split(" ", 3)[3] for c in calls].count("test") == 1  # a green check is not rerun
    assert len(run.stderr.strip().splitlines()) >= 5  # one progress line per check
    assert (tmp_path / "cache" / "pantheon-lane" / "red-logs" / "check.retry.log").exists()


def test_an_interrupted_record_leaves_the_table_as_it_was(tmp_path: Path, record_env):
    old = _write_table(tmp_path, ROWS)
    before = old.read_text(encoding="utf-8")
    (tmp_path / "plan" / "accept_PARITY_A_ONLY=1").write_text("interrupt")
    run = _record(tmp_path, record_env)
    assert run.returncode != 0
    assert old.read_text(encoding="utf-8") == before
    assert [p.name for p in old.parent.iterdir() if ".tmp" in p.name] == []


def test_record_names_the_background_job_in_its_help(tmp_path: Path):
    helptext = _red(tmp_path, "--help").stdout
    assert "background job" in helptext and "never wait" in helptext


# ── verify ───────────────────────────────────────────────────────────────────
@pytest.fixture
def verify_env(tmp_path: Path) -> tuple[Path, dict[str, str], Path]:
    checkout = tmp_path / "co"
    for name in ("src/project_board_ui.rs",):
        (checkout / "apps/desktop-gpui" / name).parent.mkdir(parents=True, exist_ok=True)
        (checkout / "apps/desktop-gpui" / name).write_text("// base\n", encoding="utf-8")
    _git(checkout, "init", "-q")
    _git(checkout, "add", "-A")
    _git(checkout, "commit", "-qm", "base")
    (checkout / "apps/desktop-gpui/src/project_board_ui.rs").write_text("// changed\n", encoding="utf-8")
    bin_ = tmp_path / "bin"
    bin_.mkdir()
    out = tmp_path / "remote.out"
    _script(bin_ / "ssh", f'case " $* " in *" __prepare "*) exit 0 ;; esac\ncat {out}\nexit "$(cat {out}.rc)"\n')
    _script(bin_ / "rsync", "exit 0\n")
    env = _env(tmp_path, LANE_ROOT=str(checkout), LANE_HOST="fake", PATH=f"{bin_}:{os.environ['PATH']}")
    return checkout, env, out


def _verify(env: dict[str, str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["bash", str(SCRIPTS / "lane"), "verify"], env=env, capture_output=True, text=True,
                          timeout=60, check=False)


def _remote_says(out: Path, text: str, rc: int) -> None:
    out.write_text(text, encoding="utf-8")
    Path(f"{out}.rc").write_text(str(rc), encoding="utf-8")


def test_a_failure_beta_has_too_is_named_and_exits_4_but_never_passes(tmp_path: Path, verify_env):
    _, env, out = verify_env
    _write_table(tmp_path, [("check", "red", "", "error[E0308]: mismatched types")], sha="b" * 10)
    _remote_says(out, "error[E0308]: mismatched types\nlane: step check FAILED in 2.0s\n", 1)
    run = _verify(env)
    assert run.returncode == 4, run.stderr
    assert (f"lane: check fails the same way on beta {'b' * 10} (recorded 2h ago): not caused by this change. "
            "It still proves nothing about it.") in run.stderr
    last = run.stderr.strip().splitlines()[-1]
    assert last.startswith("lane: verify FAILED (exit 4)") and "same way on beta" in last


def test_a_failure_beta_has_with_other_words_is_shown_beside_beta_s_and_keeps_exit_1(tmp_path: Path, verify_env):
    _, env, out = verify_env
    _write_table(tmp_path, [("check", "flaky", "", "error[E0308]: mismatched types")])
    _remote_says(out, "error[E0599]: no method named frob\nlane: step check FAILED in 2.0s\n", 1)
    run = _verify(env)
    assert run.returncode == 1
    assert "lane: check is red on beta too, but fails differently here: look at it." in run.stderr
    assert "here: error[E0599]: no method named frob" in run.stderr
    assert "beta: error[E0308]: mismatched types" in run.stderr
    assert "same way" not in run.stderr


@pytest.mark.parametrize("rows", [[("check", "green", "", "")], []])
def test_a_green_or_unrecorded_check_that_fails_here_says_nothing_new(tmp_path: Path, verify_env, rows):
    _, env, out = verify_env
    if rows:
        _write_table(tmp_path, rows)
    _remote_says(out, "error[E0308]: mismatched types\nlane: step check FAILED in 2.0s\n", 1)
    run = _verify(env)
    assert run.returncode == 1
    assert "beta" not in run.stderr and "lane: verify FAILED (exit 1)" in run.stderr


def test_exit_4_needs_every_failed_step_to_be_beta_s(tmp_path: Path, verify_env):
    _, env, out = verify_env
    _write_table(tmp_path, [("check", "red", "", "error[E0308]: x"),
                            ("PARITY_PROJECT_BOARD_ONLY", "red", "", BOARD)])
    both = ("error[E0308]: x\nlane: step check FAILED in 2.0s\n" + BOARD + "\n"
            "lane: step accept PARITY_PROJECT_BOARD_ONLY=1 FAILED in 2.0s\n")
    _remote_says(out, both, 1)
    assert _verify(env).returncode == 4
    _remote_says(out, both.replace(BOARD, "AssertionError: other"), 1)
    run = _verify(env)
    assert run.returncode == 1  # one of them is this change's, so the run is just failed
    assert "check fails the same way on beta" in run.stderr and "fails differently" in run.stderr


def test_a_lane_that_could_not_run_is_never_called_beta_s(tmp_path: Path, verify_env):
    _, env, out = verify_env
    _write_table(tmp_path, [("check", "red", "", "ssh: connect refused")])
    _remote_says(out, "ssh: connect refused\n", 255)
    run = _verify(env)
    assert run.returncode != 4 and "same way" not in run.stderr


# ── editing a lane in flight ─────────────────────────────────────────────────
def test_editing_lane_while_it_runs_does_not_break_the_run(tmp_path: Path, verify_env):
    checkout, _, _ = verify_env
    scripts = tmp_path / "copy"
    shutil.copytree(SCRIPTS, scripts, ignore=shutil.ignore_patterns("__pycache__"))
    ready, go = tmp_path / "ready", tmp_path / "go"
    os.mkfifo(ready)
    os.mkfifo(go)
    bin_ = tmp_path / "bin2"
    bin_.mkdir()
    # The slow step: the remote half announces itself, then blocks until the test has rewritten lane.
    _script(bin_ / "ssh", f'case " $* " in *" __prepare "*) exit 0 ;; esac\n'
            f'echo up > {ready}\nread -r _ < {go}\necho "lane: step check ok in 1.0s"\n')
    _script(bin_ / "rsync", "exit 0\n")
    env = _env(tmp_path, LANE_ROOT=str(checkout), LANE_HOST="fake", PATH=f"{bin_}:{os.environ['PATH']}")
    proc = subprocess.Popen(["bash", str(scripts / "lane"), "check"], env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True)
    try:
        assert ready.read_text(encoding="utf-8").strip() == "up"  # lane is inside its slow step
        lane = scripts / "lane"
        lane.write_text("#!/usr/bin/env bash\nif then fi ((( this is not shell\n" * 400, encoding="utf-8")
        go.write_text("go\n", encoding="utf-8")
        _, err = proc.communicate(timeout=30)
    finally:
        proc.kill()
    assert proc.returncode == 0, err
    assert "lane: check ok" in err and "syntax error" not in err


def test_editing_lane_remote_while_it_runs_does_not_break_the_run(tmp_path: Path):
    home = tmp_path / "home"
    home.mkdir()
    ready, go = tmp_path / "ready", tmp_path / "go"
    os.mkfifo(ready)
    os.mkfifo(go)
    bin_ = tmp_path / "bin"
    bin_.mkdir()
    _script(bin_ / "bwrap", 'while [ "$1" != cargo ]; do shift; done\nexec "$@"\n')
    _script(bin_ / "cargo", f'echo up > {ready}\nread -r _ < {go}\necho "    Finished dev"\n')
    remote = tmp_path / "lane-remote.sh"
    shutil.copy(SCRIPTS / "lane-remote.sh", remote)
    env = _env(tmp_path, HOME=str(home), PATH=f"{bin_}:{os.environ['PATH']}")
    prep = subprocess.run(["bash", str(remote), "wt", "1", "fast", "__prepare"], env=env, capture_output=True,
                          text=True, timeout=30, check=False)
    assert prep.returncode == 0, prep.stderr
    proc = subprocess.Popen(["bash", str(remote), "wt", "1", "fast", "check"], env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True)
    try:
        assert ready.read_text(encoding="utf-8").strip() == "up"
        remote.write_text("#!/usr/bin/env bash\nif then fi ((( this is not shell\n" * 400, encoding="utf-8")
        go.write_text("go\n", encoding="utf-8")
        _, err = proc.communicate(timeout=30)
    finally:
        proc.kill()
    assert proc.returncode == 0, err
    assert "lane: step check ok" in err and "syntax error" not in err
