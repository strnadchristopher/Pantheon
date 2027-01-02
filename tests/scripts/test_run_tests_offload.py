"""A wide test run on a small computer that schedules work goes to a build machine."""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="bash runner")
REPO = Path(__file__).resolve().parents[2]


@pytest.fixture
def small_computer(tmp_path):
    repo = tmp_path / "repo"
    for folder in ("scripts", "apps/desktop-gpui/scripts", "tests/agent"):
        (repo / folder).mkdir(parents=True)
    shutil.copy(REPO / "scripts/run_tests.sh", repo / "scripts/run_tests.sh")
    # Reached only when the run stays here.
    (repo / "scripts/_activation.sh").write_text("echo here; exit 7\n", encoding="utf-8")
    (repo / "tests/agent/test_one.py").write_text("", encoding="utf-8")
    (tmp_path / "bin").mkdir()
    for path, body in ((tmp_path / "bin/nproc", "echo 6"),
                       (repo / "apps/desktop-gpui/scripts/lane", 'echo "lane $*"; exit "${LANE_RC:-0}"')):
        path.write_text(f"#!/usr/bin/env bash\n{body}\n", encoding="utf-8")
        path.chmod(0o755)
    queue = tmp_path / ".hermes/plugin-data/compute-scheduler/queue.db"
    queue.parent.mkdir(parents=True)
    queue.touch()

    def run(*args, **extra):
        env = {"PATH": f"{tmp_path / 'bin'}:{os.environ['PATH']}", "HOME": str(tmp_path), **extra}
        done = subprocess.run(["bash", "scripts/run_tests.sh", *args], cwd=repo, env=env,
                              check=False, capture_output=True, text=True, encoding="utf-8", timeout=20)
        return done.returncode, done.stdout.split("\n")[0]

    return run


def test_a_wide_run_leaves_and_reports_the_lanes_verdict(small_computer):
    assert small_computer("tests/agent") == (0, "lane pytest tests/agent")
    assert small_computer("-q") == (0, "lane pytest -q")
    assert small_computer("tests/agent", LANE_RC="1")[0] == 1


def test_a_narrow_run_stays_and_so_does_one_that_finds_no_machine(small_computer):
    assert small_computer("tests/agent/test_one.py") == (7, "here")
    assert small_computer("tests/agent", PANTHEON_TESTS_HERE="1") == (7, "here")
    assert small_computer("tests/agent", LANE_RC="2")[0] == 7
