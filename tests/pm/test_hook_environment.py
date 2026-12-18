"""A git hook borrows an equivalent test environment instead of building its own.

``pm.testenv.borrowed_hook_python`` is the one decision; ``scripts/_activation.sh`` consults it only
when ``scripts/hook-just`` marked the process as a git hook. The environments here are real venvs and
the shell side runs real bash against a stub bootstrap interpreter and a stub ``setup-hermes.sh``.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import venv

import pytest

from pm import operations, testenv


pytestmark = pytest.mark.platforms("posix")
REPO = Path(__file__).resolve().parents[2]
EXPECTED = "a" * 64
GENERATION = "gen-" + "1" * 32


def _install(installs: Path, key: str, *, inputs: str = EXPECTED, extras=("all",), groups=("dev", "test"),
             checkout: Path | None = None) -> Path:
    state = installs / key
    root = state / "test-environment"
    venv.EnvBuilder(with_pip=False).create(root / GENERATION / "venv")
    (root / "active.json").write_text(json.dumps(
        {"generation": GENERATION, "inputs": inputs, "extras": list(extras), "groups": list(groups)}))
    (state / "inputs").mkdir(parents=True)
    (state / "inputs" / ".project-root").write_text(str(checkout if checkout is not None else REPO))
    return root / GENERATION / "venv" / "bin" / "python"


@pytest.fixture
def expected(monkeypatch):
    monkeypatch.setattr(operations, "project_environment_identity", lambda project, *, extras, groups: EXPECTED)


def test_borrows_an_install_whose_test_environment_has_the_same_inputs(tmp_path, expected):
    _install(tmp_path, "other-inputs", inputs="b" * 64)
    python = _install(tmp_path, "same")
    assert testenv.borrowed_hook_python(REPO, tmp_path) == python
    before = sorted(p.relative_to(tmp_path).as_posix() for p in tmp_path.rglob("*"))
    testenv.borrowed_hook_python(REPO, tmp_path)
    assert sorted(p.relative_to(tmp_path).as_posix() for p in tmp_path.rglob("*")) == before  # read-only


@pytest.mark.parametrize("field", ["inputs", "extras", "groups"])
def test_a_differing_field_falls_back_to_the_build(tmp_path, expected, field):
    _install(tmp_path, "other", **{field: "b" * 64 if field == "inputs" else ("all", "extra") if field == "extras" else ("dev",)})
    assert testenv.borrowed_hook_python(REPO, tmp_path) is None


def test_nothing_to_borrow_when_the_toolchain_is_not_staged(tmp_path, monkeypatch):
    _install(tmp_path, "same")
    monkeypatch.setattr(operations, "project_environment_identity", lambda project, *, extras, groups: None)
    assert testenv.borrowed_hook_python(REPO, tmp_path) is None


def test_an_interpreter_that_does_not_run_is_not_borrowed(tmp_path, expected):
    python = _install(tmp_path, "broken")
    python.unlink()
    python.write_text("#!/bin/sh\nexit 3\n")
    python.chmod(0o755)
    assert testenv.borrowed_hook_python(REPO, tmp_path) is None


def test_an_install_whose_checkout_is_gone_is_skipped_because_the_orphan_collector_removes_it(tmp_path, expected):
    _install(tmp_path, "orphan", checkout=tmp_path / "deleted-worktree")
    assert testenv.borrowed_hook_python(REPO, tmp_path) is None


def test_the_borrowed_interpreter_imports_the_calling_checkout_and_nothing_else(tmp_path, expected):
    python = _install(tmp_path, "same")
    checkout = tmp_path / "checkout"
    (checkout / "hermes_cli").mkdir(parents=True)
    (checkout / "hermes_cli" / "__init__.py").write_text("")
    probe = "import hermes_cli; print(hermes_cli.__file__)"
    env = {"PATH": os.environ["PATH"]}
    with_checkout = subprocess.run([str(python), "-c", probe], env={**env, "PYTHONPATH": str(checkout)},
                                   cwd="/", capture_output=True, text=True, check=False)
    assert with_checkout.stdout.strip() == str(checkout / "hermes_cli" / "__init__.py")
    without = subprocess.run([str(python), "-c", probe], env={**env, "PYTHONPATH": ""},
                             cwd="/", capture_output=True, text=True, check=False)
    assert without.returncode != 0 and "No module named 'hermes_cli'" in without.stderr
    for name in ("pm", "hermes_constants", "agent"):
        absent = subprocess.run([str(python), "-c", f"import {name}"], env={**env, "PYTHONPATH": ""},
                                cwd="/", capture_output=True, text=True, check=False)
        assert absent.returncode != 0, name


def _shell(tmp_path: Path, *, hook: bool, borrow: bool) -> tuple[subprocess.CompletedProcess, Path]:
    """Run hermes_ensure_env for a checkout with no install; return the result and the setup marker."""
    repo = tmp_path / "repo"
    repo.mkdir(exist_ok=True)
    marker = tmp_path / "setup-ran"
    (repo / "setup-hermes.sh").write_text(f"#!/bin/sh\ntouch '{marker}'\nexit 1\n")
    store = tmp_path / "runtime" / "python-3.0.0"
    (store / "bin").mkdir(parents=True, exist_ok=True)
    stub = store / "bin" / "python3"
    stub.write_text('#!/bin/sh\ncase "$*" in\n  *--hook*) [ -n "$STUB_BORROW" ] && echo "export BORROWED=yes" && exit 0;;\nesac\nexit 1\n')
    stub.chmod(0o755)
    env = {"PATH": os.environ["PATH"], "HERMES_RUNTIME_DIR": str(tmp_path / "runtime"), "HOME": str(tmp_path)}
    if hook:
        env["__HERMES_GIT_HOOK"] = "1"
    if borrow:
        env["STUB_BORROW"] = "1"
    result = subprocess.run(
        ["bash", "-c", f'. "{REPO}/scripts/_activation.sh"; hermes_ensure_env "{repo}"; echo "status=$? borrowed=${{BORROWED:-no}}"'],
        env=env, capture_output=True, text=True, check=False)
    return result, marker


def test_a_hook_with_a_matching_environment_builds_nothing(tmp_path):
    result, marker = _shell(tmp_path, hook=True, borrow=True)
    assert "status=0 borrowed=yes" in result.stdout, result.stderr
    assert not marker.exists()


def test_a_hook_without_a_matching_environment_builds_as_before(tmp_path):
    result, marker = _shell(tmp_path, hook=True, borrow=False)
    assert marker.exists() and "status=1" in result.stdout


def test_a_non_hook_entry_never_borrows(tmp_path):
    result, marker = _shell(tmp_path, hook=False, borrow=True)
    assert marker.exists() and "borrowed=no" in result.stdout


def test_only_scripts_hook_just_marks_a_hook():
    text = (REPO / "scripts" / "hook-just").read_text()
    assert "export __HERMES_GIT_HOOK=1" in text
    others = [p for p in (REPO / "scripts").iterdir() if p.is_file() and p.name != "hook-just"
              and "export __HERMES_GIT_HOOK" in p.read_text(errors="ignore")]
    assert others == []
