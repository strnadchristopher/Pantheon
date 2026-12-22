"""``scripts/where``: finds code anywhere in the repository from the words of a request."""

from __future__ import annotations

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
    for name in ("where", "where-words"):
        shutil.copy(REPO / "scripts" / name, root / "scripts" / name)
    return root


def _where(repo: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run([sys.executable, str(repo / "scripts" / "where"), *args], capture_output=True, text=True,
                          timeout=30, check=False, env={**os.environ, "XDG_CACHE_HOME": str(repo.parent / "cache")})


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
    assert _where(repo, "--in", "gateway", "zeppelin").returncode == 1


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
