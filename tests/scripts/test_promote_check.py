"""`scripts/promote-check`: lane verify against main plus the full journeys, and only what is newly red."""

from __future__ import annotations

import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="the lane tools are POSIX shell")

# A stub lane: answers --plan from plan.txt, and for a run writes <cmd>.log where lane keeps its log.
STUB_LANE = r"""#!/usr/bin/env bash
set -eu
stub="$STUB_DIR"
echo "$*" >> "$stub/calls"
if [ "$1" = verify ] && [ "${2-}" = --plan ]; then cat "$stub/plan.txt"; exit 0; fi
state="${XDG_CACHE_HOME}/pantheon-lane"
mkdir -p "$state"
cp "$stub/$1.log" "$state/last-$LANE_NAME.log"
exit "$(cat "$stub/$1.rc")"
"""

BOARD_RED = "AssertionError: the card never opened"


def _lane_log(*steps: tuple[str, str | None]) -> str:
    out = []
    for step, failure in steps:
        if failure:
            out += [f"running {step}", failure, f"lane: step {step} FAILED in 3.0s"]
        else:
            out += [f"lane: step {step} ok in 1.0s"]
    return "\n".join(out) + "\n"


@pytest.fixture
def tree(tmp_path: Path):
    root = tmp_path / "Pantheon"
    scripts = root / "apps" / "desktop-gpui" / "scripts"
    scripts.mkdir(parents=True)
    (root / "scripts").mkdir()
    shutil.copy(REPO / "scripts" / "promote-check", root / "scripts" / "promote-check")
    shutil.copy(REPO / "apps" / "desktop-gpui" / "scripts" / "beta-red", scripts / "beta-red")
    lane = scripts / "lane"
    lane.write_text(STUB_LANE, encoding="utf-8")
    lane.chmod(lane.stat().st_mode | stat.S_IXUSR)
    stub = tmp_path / "stub"
    stub.mkdir()
    cache = tmp_path / "cache"
    (cache / "pantheon-lane").mkdir(parents=True)
    (cache / "pantheon-lane" / "red-linux-x86_64.tsv").write_text(
        f"check\tgreen\t1.2\t\tabc\t1\nPARITY_BOARD_ONLY\tred\t9.0\t{BOARD_RED}\tabc\t1\n", encoding="utf-8")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "LANE_", "PARITY_"))}
    env.update(STUB_DIR=str(stub), XDG_CACHE_HOME=str(cache))
    return root, stub, env


def _run(root: Path, env: dict[str, str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run([sys.executable, str(root / "scripts" / "promote-check")], cwd=root, env=env,
                          capture_output=True, text=True, timeout=60, check=False)


def _stub(stub: Path, plan: str, **runs: tuple[str, int]) -> None:
    (stub / "plan.txt").write_text(plan, encoding="utf-8")
    for cmd, (log, rc) in runs.items():
        (stub / f"{cmd}.log").write_text(log, encoding="utf-8")
        (stub / f"{cmd}.rc").write_text(str(rc), encoding="utf-8")


def test_known_beta_red_is_not_newly_red(tree) -> None:
    root, stub, env = tree
    _stub(stub, "check\ntest\naccept PARITY_BOARD_ONLY=1\n",
          verify=(_lane_log(("check", None), ("accept PARITY_BOARD_ONLY=1", BOARD_RED)), 4),
          accept=(_lane_log(("accept", None)), 0))

    run = _run(root, env)

    assert run.returncode == 0, run.stdout + run.stderr
    assert "nothing newly red against origin/main" in run.stdout
    calls = (stub / "calls").read_text(encoding="utf-8").splitlines()
    assert calls == ["verify --plan --base origin/main", "verify --base origin/main", "accept"]


def test_a_new_failure_is_printed_and_fails(tree) -> None:
    root, stub, env = tree
    _stub(stub, "check\ntest\n",
          verify=(_lane_log(("check", None), ("test", None)), 0),
          accept=(_lane_log(("accept", "parity_driver.Unavailable: the settings page never painted")), 1))

    run = _run(root, env)

    assert run.returncode == 1
    assert "newly red against origin/main" in run.stdout
    assert "  accept: parity_driver.Unavailable: the settings page never painted" in run.stdout


def test_red_on_beta_but_failing_differently_is_newly_red(tree) -> None:
    root, stub, env = tree
    _stub(stub, "accept PARITY_BOARD_ONLY=1\n",
          verify=(_lane_log(("accept PARITY_BOARD_ONLY=1", "AssertionError: the column is empty")), 1),
          accept=(_lane_log(("accept", None)), 0))

    run = _run(root, env)

    assert run.returncode == 1
    assert "accept PARITY_BOARD_ONLY=1: AssertionError: the column is empty" in run.stdout
    assert f"red on beta too, but differently: {BOARD_RED}" in run.stdout


def test_verify_that_already_runs_the_full_journey_is_not_repeated(tree) -> None:
    root, stub, env = tree
    _stub(stub, "check\ntest\naccept\n", verify=(_lane_log(("check", None), ("accept", None)), 0))

    run = _run(root, env)

    assert run.returncode == 0
    calls = (stub / "calls").read_text(encoding="utf-8").splitlines()
    assert calls == ["verify --plan --base origin/main", "verify --base origin/main"]


def test_a_lane_that_cannot_run_stops_without_a_verdict(tree) -> None:
    root, stub, env = tree
    _stub(stub, "check\n", verify=("lane: no build host answered\n", 2))

    run = _run(root, env)

    assert run.returncode == 2
    assert "could not run" in run.stderr
    assert "newly red" not in run.stdout
