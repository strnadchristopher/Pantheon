"""`scripts/quick-check` picks the check a diff needs: cargo for Rust, ruff for Python, nothing for nothing."""

from __future__ import annotations

import importlib.machinery
import importlib.util
import os
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "quick-check"
RUFF = ["ruff"]


def _load():
    loader = importlib.machinery.SourceFileLoader("quick_check", str(SCRIPT))
    spec = importlib.util.spec_from_loader("quick_check", loader)
    assert spec is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["quick_check"] = module  # @dataclass resolves annotations through sys.modules
    loader.exec_module(module)
    return module


qc = _load()


def _git(repo: Path, *args: str) -> str:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args], cwd=repo,
                          env=env, check=True, capture_output=True, text=True).stdout.strip()


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    src = tmp_path / "apps" / "desktop-gpui" / "src"
    (src / "screen_ui").mkdir(parents=True)
    (src / "lib.rs").write_text("pub mod project_board;\npub mod screen_ui;\nmod local_attach;\n", encoding="utf-8")
    for name in ("project_board.rs", "local_attach.rs", "main.rs", "screen_ui/mod.rs"):
        (src / name).write_text("// fixture\n", encoding="utf-8")
    (tmp_path / "apps" / "desktop-gpui" / "Cargo.toml").write_text("[package]\n", encoding="utf-8")
    (tmp_path / "agent").mkdir()
    (tmp_path / "agent" / "thing.py").write_text("x = 1\n", encoding="utf-8")
    return tmp_path


def _plan(repo: Path, changed: list[str], *, local_gui: bool = True, has_cargo: bool = True):
    return qc.plan(repo, changed, "HEAD", local_gui=local_gui, has_cargo=has_cargo, ruff_cmd=RUFF,
                   has_js_tools=False)


def test_rust_outside_the_library_checks_the_whole_app_when_the_gui_headers_are_here(repo: Path) -> None:
    checks, _ = _plan(repo, ["apps/desktop-gpui/src/main.rs"], local_gui=True)

    assert [c.argv[:2] for c in checks] == [("cargo", "check")]
    assert "--no-default-features" not in checks[0].argv
    assert "--all-targets" in checks[0].argv


def test_rust_outside_the_library_goes_to_lane_check_when_the_gui_headers_are_missing(repo: Path) -> None:
    checks, _ = _plan(repo, ["apps/desktop-gpui/src/main.rs", "apps/desktop-gpui/src/project_board.rs"],
                      local_gui=False)

    assert len(checks) == 1
    assert checks[0].argv == (str(repo / "apps/desktop-gpui/scripts/lane"), "check")


def test_library_only_rust_needs_no_gui_headers(repo: Path) -> None:
    changed = ["apps/desktop-gpui/src/project_board.rs", "apps/desktop-gpui/src/screen_ui/mod.rs",
               "apps/desktop-gpui/src/local_attach.rs", "apps/desktop-gpui/src/lib.rs"]

    for local_gui in (True, False):
        checks, _ = _plan(repo, changed, local_gui=local_gui)
        assert len(checks) == 1
        argv = checks[0].argv
        assert argv[:2] == ("cargo", "check")
        assert "--no-default-features" in argv and "--lib" in argv


def test_without_cargo_every_rust_change_goes_to_lane_check(repo: Path) -> None:
    checks, _ = _plan(repo, ["apps/desktop-gpui/src/project_board.rs"], has_cargo=False)

    assert checks[0].argv[-1] == "check" and checks[0].argv[0].endswith("scripts/lane")


def test_cargo_manifest_changes_are_not_library_only(repo: Path) -> None:
    checks, _ = _plan(repo, ["apps/desktop-gpui/src/project_board.rs", "apps/desktop-gpui/Cargo.toml"],
                      local_gui=True)

    assert "--lib" not in checks[0].argv


def test_python_only_runs_ruff_on_the_changed_files(repo: Path) -> None:
    checks, _ = _plan(repo, ["agent/thing.py", "agent/deleted.py", "README.md"])

    assert len(checks) == 1
    argv = checks[0].argv
    assert argv[:2] == ("ruff", "check")
    assert argv[-2:] == ("--", "agent/thing.py")  # a deleted file has nothing to lint


def test_an_empty_diff_plans_nothing(repo: Path) -> None:
    assert _plan(repo, []) == ([], [])
    assert _plan(repo, ["README.md", "apps/desktop-gpui/README.md"]) == ([], [])


def test_an_empty_diff_says_so_and_exits_zero(repo: Path, monkeypatch, capsys) -> None:
    _git(repo, "init", "-q", "-b", "beta")
    _git(repo, "add", "-A")
    _git(repo, "commit", "-qm", "base")
    monkeypatch.setattr(qc, "REPO", repo)

    assert qc.main(["--base", "HEAD"]) == 0
    out = capsys.readouterr().out
    assert "nothing in this diff has a quick check" in out


def test_a_failure_prints_repository_relative_locations_and_exits_one(repo: Path, monkeypatch, capsys) -> None:
    _git(repo, "init", "-q", "-b", "beta")
    _git(repo, "add", "-A")
    _git(repo, "commit", "-qm", "base")
    (repo / "apps/desktop-gpui/src/project_board.rs").write_text("// changed\n", encoding="utf-8")
    monkeypatch.setattr(qc, "REPO", repo)
    monkeypatch.setattr(qc, "gui_ready", lambda: False)
    output = ("    Checking hermes-desktop-gpui v0.1.0\n"
              "src/windows_identity.rs:17:7: warning: constant `SHORTCUT_MARKER` is never used\n"
              "src/project_board.rs:3:5: error[E0425]: cannot find value `x` in this scope\n"
              "error: could not compile `hermes-desktop-gpui` (lib) due to 1 previous error\n")
    seen = []
    monkeypatch.setattr(qc, "run", lambda check: (seen.append(check.argv), (101, output))[1])

    assert qc.main(["--base", "HEAD"]) == 1
    out = capsys.readouterr().out
    assert "--lib" in seen[0]
    assert "  apps/desktop-gpui/src/project_board.rs:3:5: error[E0425]: cannot find value `x` in this scope" in out
    assert "SHORTCUT_MARKER" not in out
    assert "Checking" not in out


def test_a_changed_file_that_calls_the_command_hermes_fails_quick_check(repo: Path) -> None:
    (repo / "README.md").write_text("Run `hermes doctor`.\n", encoding="utf-8")
    [check], _notes = _plan(repo, ["README.md"])
    code, output = qc.run(check)
    assert code == 1
    assert "README.md:1" in output
