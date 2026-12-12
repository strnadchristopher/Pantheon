from __future__ import annotations

import os
from pathlib import Path

from scripts.ci.cargo_mtime_cache import restore_state, save_state


def test_restore_only_touches_byte_identical_files(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    src = repo / "src"
    src.mkdir(parents=True)
    unchanged = src / "unchanged.rs"
    edited = src / "edited.rs"
    added = src / "added.rs"
    unchanged.write_text("pub const A: i32 = 1;\n", encoding="utf-8")
    edited.write_text("pub const B: i32 = 2;\n", encoding="utf-8")

    old_ns = 1_700_000_000_000_000_000
    os.utime(unchanged, ns=(old_ns, old_ns))
    os.utime(edited, ns=(old_ns, old_ns))

    state = tmp_path / "target" / ".cargo-source-mtimes.json"
    assert save_state(repo, state, ["src"]) == 2

    # Simulate a fresh checkout stamping every file with a new timestamp, plus one edit and one new file.
    fresh_ns = 1_790_000_000_000_000_000
    os.utime(unchanged, ns=(fresh_ns, fresh_ns))
    edited.write_text("pub const B: i32 = 3;\n", encoding="utf-8")
    os.utime(edited, ns=(fresh_ns, fresh_ns))
    added.write_text("pub const C: i32 = 4;\n", encoding="utf-8")
    os.utime(added, ns=(fresh_ns, fresh_ns))

    restored, changed = restore_state(repo, state, ["src"])
    assert restored == 1
    assert changed == 2
    assert unchanged.stat().st_mtime_ns == old_ns
    assert edited.stat().st_mtime_ns == fresh_ns
    assert added.stat().st_mtime_ns == fresh_ns


def test_restore_handles_missing_or_corrupt_state_fail_closed(tmp_path: Path) -> None:
    repo = tmp_path / "repo"
    repo.mkdir()
    sample = repo / "lib.rs"
    sample.write_text("fn main() {}\n", encoding="utf-8")
    before_ns = sample.stat().st_mtime_ns

    missing = tmp_path / "missing.json"
    assert restore_state(repo, missing, ["lib.rs"]) == (0, 0)
    assert sample.stat().st_mtime_ns == before_ns

    corrupt = tmp_path / "corrupt.json"
    corrupt.write_text("{not-json", encoding="utf-8")
    assert restore_state(repo, corrupt, ["lib.rs"]) == (0, 0)
    assert sample.stat().st_mtime_ns == before_ns
