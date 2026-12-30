"""``scripts/where``: finds code anywhere in the repository from the words of a request."""

from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]

FILES = {
    "AGENTS.md": "root guide\n",
    "gateway/AGENTS.md": "gateway guide\n",
    "gateway/pairing.py": (
        "import os\n\n\nclass PairingCode:\n    pass\n\n\n"
        "@cached\ndef expire_pairing_code(device):\n    \"\"\"Drop a stale device code.\"\"\"\n    return device\n"),
    "gateway/other.py": "def unrelated():\n    return 1\n",
    "web/src/Invoice.tsx": (
        "import React from 'react'\n\nexport const TAX = 1\n\n"
        "export default function InvoiceTable() {\n  return <p>overdue invoice</p>\n}\n"),
    "tests/test_pairing.py": "def test_expire_pairing_code_for_a_device():\n    pass\n",
}


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    for name, text in FILES.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(text, encoding="utf-8")
    (root / "scripts").mkdir()
    for name in ("where", "where-words", "quick-check", "push_base.py"):
        shutil.copy(REPO / "scripts" / name, root / "scripts" / name)
    _git(root, "init", "-q", "-b", "beta")
    _git(root, "add", "-A")
    _git(root, "commit", "-qm", "base")
    return root


def _git(repo: Path, *args: str) -> None:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.hooksPath=/dev/null", *args],
                   cwd=repo, check=True, capture_output=True, timeout=30,
                   env={**env, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"})


def _where(repo: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run([sys.executable, str(repo / "scripts" / "where"), *args], capture_output=True, text=True,
                          timeout=30, check=False, env={**os.environ, "XDG_CACHE_HOME": str(repo.parent / "cache")})


SWIFT = """import SwiftUI

/// The list of routines.
struct RoutinesView: View {
    let title: String

    var body: some View {
        Text("nothing scheduled")
    }

    @ViewBuilder private func snoozeButton(_ id: String) -> some View {
        Button("Snooze") {}
    }

    init(title: String) { self.title = title }
}

extension RoutinesView {
    private static func overdueCount() -> Int { 0 }
}
"""


@pytest.mark.parametrize(("request_", "want"), [
    ("list of routines", "UI/RoutinesView.swift:3  RoutinesView  ("),
    ("nothing scheduled", "UI/RoutinesView.swift:7  body  ("),
    ("snooze button", "UI/RoutinesView.swift:11  snoozeButton  ("),
    ("overdue count", "UI/RoutinesView.swift:19  overdueCount  ("),
])
def test_finds_swift_types_views_and_functions(repo: Path, request_: str, want: str):
    (repo / "UI").mkdir()
    (repo / "UI/RoutinesView.swift").write_text(SWIFT, encoding="utf-8")
    (repo / "UI/RoutinesTests.swift").write_text(SWIFT, encoding="utf-8")
    out = _where(repo, "--in", "UI", request_).stdout
    assert out.startswith(want)
    assert "RoutinesTests" not in out


@pytest.mark.platforms("posix")
def test_code_where_searches_the_repo_it_is_run_in_with_the_source_at_a_ref(repo: Path):
    """The Pantheon clone has a branch without `where` checked out, as a working checkout often does."""
    _git(repo, "branch", "published")
    _git(repo, "rm", "-q", "scripts/where", "scripts/where-words")
    other = repo.parent / "other"
    (other / "src/deep").mkdir(parents=True)
    (other / "src/mail.py").write_text("import os\n\n\ndef send_invoice():\n    return 1\n", encoding="utf-8")
    _git(other, "init", "-q")

    def run(folder: Path, ref: str, *args: str) -> subprocess.CompletedProcess[str]:
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        return subprocess.run([str(REPO / "scripts/code-where"), *args], cwd=folder, capture_output=True, text=True,
                              timeout=30, check=False,
                              env={**env, "XDG_CACHE_HOME": str(repo.parent / "cache"), "CODE_WHERE_REF": ref,
                                   "CODE_WHERE_PANTHEON": str(repo), "GIT_CEILING_DIRECTORIES": str(repo.parent)})

    for _again in range(2):
        found = run(other / "src/deep", "published", "--top", "1", "send the invoice")
        assert (found.returncode, found.stdout, found.stderr) == (0, "src/mail.py:4  send_invoice  (send invoice)\n", "")
    assert "where-words" not in run(other, "published", "zeppelin").stdout
    assert "no scripts/where at nowhere" in run(other, "nowhere", "invoice").stderr
    assert "not inside a git repository" in run(repo.parent, "published", "invoice").stderr


def _caches(repo: Path) -> list[Path]:
    return sorted((repo.parent / "cache" / "pantheon-where").glob("*/*.json"))


def test_finds_a_python_function_at_its_decorator_and_names_the_guide_to_read(repo: Path):
    lines = _where(repo, "--in", "gateway", "the pairing code of a device should expire").stdout.splitlines()
    assert lines[0].startswith("gateway/pairing.py:8  expire_pairing_code  (")
    assert lines[-2:] == ["Read first: gateway/AGENTS.md", "Check: scripts/quick-check"]


def test_finds_a_typescript_function(repo: Path):
    first = _where(repo, "--in", "web", "overdue invoice table").stdout.splitlines()[0]
    assert first.startswith("web/src/Invoice.tsx:5  InvoiceTable  (")


def test_in_searches_only_that_area_and_refuses_what_is_not_one(repo: Path):
    assert "gateway/" not in _where(repo, "--in", "web", "overdue pairing invoice").stdout
    for bad in ("nowhere", "..", "/"):
        run = _where(repo, "--in", bad, "invoice")
        assert (run.returncode, "takes a directory of this repository" in run.stdout) == (2, True)


def test_without_an_area_it_searches_everything_and_names_the_command_for_each_likely_area(repo: Path):
    request = "the device's pairing code"
    out = _where(repo, request).stdout
    assert out.startswith("gateway/pairing.py:")
    assert "tests/" not in out  # a test repeats the words of the code it covers
    command = next(line for line in out.splitlines() if "--in gateway" in line)
    again = subprocess.run(["bash", "-c", command.replace("scripts/where", f"'{sys.executable}' scripts/where", 1)],
                           cwd=repo, capture_output=True, text=True, timeout=30, check=False,
                           env={**os.environ, "XDG_CACHE_HOME": str(repo.parent / "cache")})
    assert again.stdout.startswith("gateway/pairing.py:")


def test_an_edited_file_is_read_again(repo: Path):
    _where(repo, "--in", "gateway", "pairing")
    (repo / "gateway/other.py").write_text("import os\n\n\ndef zeppelin_mooring():\n    return 1\n", encoding="utf-8")
    assert _where(repo, "--in", "gateway", "zeppelin").stdout.startswith("gateway/other.py:4  zeppelin_mooring")
    (repo / "gateway/other.py").unlink()
    unknown = _where(repo, "--in", "gateway", "zeppelin")
    assert unknown.returncode == 1 and "where-words" in unknown.stdout


@pytest.mark.parametrize("damage", ["", "{", "[]", '{"version": 1}', "\x00\xff"])
def test_a_corrupt_cache_is_rebuilt(repo: Path, damage: str):
    want = _where(repo, "pairing code").stdout
    assert _caches(repo)
    for path in _caches(repo):
        path.write_text(damage, encoding="utf-8")
    run = _where(repo, "pairing code")
    assert (run.returncode, run.stdout, run.stderr) == (0, want, "")
    assert all(path.read_text(encoding="utf-8") != damage for path in _caches(repo))


def test_a_cache_that_cannot_be_written_does_not_stop_the_search(repo: Path):
    (repo.parent / "cache").write_text("a file where the folder should be", encoding="utf-8")
    run = _where(repo, "pairing code")
    assert (run.returncode, run.stderr) == (0, "")
    assert run.stdout.startswith("gateway/pairing.py:")


def _quick_check(repo: Path, monkeypatch, capsys) -> tuple[int, str, str]:
    """This repository's quick-check, judging the fixture's diff with a Python lint that always passes."""
    loader = importlib.machinery.SourceFileLoader("quick_check_for_where", str(REPO / "scripts" / "quick-check"))
    qc = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    monkeypatch.setitem(sys.modules, loader.name, qc)
    loader.exec_module(qc)
    monkeypatch.setattr(qc, "REPO", repo)
    monkeypatch.setattr(qc, "plan", lambda *_: ([qc.Check("ruff", (sys.executable, "-c", ""), repo)], []))
    monkeypatch.setenv("XDG_CACHE_HOME", str(repo.parent / "cache"))
    code = qc.main(["--base", "HEAD"])
    return (code, *capsys.readouterr())


def _misses(repo: Path) -> list[dict]:
    log = repo.parent / "cache" / "pantheon-where" / "misses.jsonl"
    return [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()] if log.exists() else []


OK = (0, "quick-check: ok (ruff)\n", "")


def test_work_outside_the_results_is_logged_once_and_suggests_a_word(repo: Path, monkeypatch, capsys):
    _where(repo, "--in", "gateway", "handshake pairing")
    (repo / "gateway/other.py").write_text("def unrelated():\n    return 2\n", encoding="utf-8")
    (repo / "gateway/pairing_new.py").write_text("x = 1\n", encoding="utf-8")  # new: no search could return it

    assert _quick_check(repo, monkeypatch, capsys) == OK
    assert _quick_check(repo, monkeypatch, capsys) == OK

    (miss,) = _misses(repo)
    assert (miss["request"], miss["area"], miss["files"]) == ("handshake pairing", "gateway", ["gateway/other.py"])
    words_before = (repo / "scripts/where-words").read_bytes()
    out = _where(repo, "--misses").stdout
    assert "\n  handshake = other\n" in out
    assert (repo / "scripts/where-words").read_bytes() == words_before
    with (repo / "scripts/where-words").open("a", encoding="utf-8") as table:
        table.write("handshake = other\n")
    assert "handshake = other" not in _where(repo, "--misses").stdout


def test_a_request_with_no_result_at_all_is_a_miss(repo: Path, monkeypatch, capsys):
    assert _where(repo, "zeppelin").returncode == 1
    (repo / "gateway/other.py").write_text("x = 2\n", encoding="utf-8")
    assert _quick_check(repo, monkeypatch, capsys) == OK
    assert [miss["request"] for miss in _misses(repo)] == ["zeppelin"]


def test_changing_a_returned_file_or_only_tests_is_not_a_miss(repo: Path, monkeypatch, capsys):
    _where(repo, "--in", "gateway", "pairing code")
    (repo / "tests/test_pairing.py").write_text("x = 1\n", encoding="utf-8")
    assert _quick_check(repo, monkeypatch, capsys) == OK
    (repo / "gateway/other.py").write_text("x = 2\n", encoding="utf-8")
    (repo / "gateway/pairing.py").write_text("x = 3\n", encoding="utf-8")
    assert _quick_check(repo, monkeypatch, capsys) == OK
    assert _misses(repo) == []


def test_quick_check_is_unchanged_without_a_search_or_a_writable_cache(repo: Path, monkeypatch, capsys):
    (repo / "gateway/other.py").write_text("x = 2\n", encoding="utf-8")
    assert _quick_check(repo, monkeypatch, capsys) == OK
    assert _misses(repo) == []
    (repo.parent / "cache").write_text("a file where the folder should be", encoding="utf-8")
    _where(repo, "pairing code")
    assert _quick_check(repo, monkeypatch, capsys) == OK


def test_only_the_newest_500_misses_are_kept(repo: Path, monkeypatch, capsys):
    log = repo.parent / "cache" / "pantheon-where" / "misses.jsonl"
    log.parent.mkdir(parents=True)
    log.write_text("".join(f'{{"n": {n}}}\n' for n in range(500)), encoding="utf-8")
    _where(repo, "zeppelin")
    (repo / "gateway/other.py").write_text("x = 2\n", encoding="utf-8")
    assert _quick_check(repo, monkeypatch, capsys) == OK
    kept = _misses(repo)
    assert (len(kept), kept[0], kept[-1]["request"]) == (500, {"n": 1}, "zeppelin")
