#!/usr/bin/env python3
"""Coverage evidence for ``scripts/test_value_audit.py``.

The static scorer only proposes candidates. A candidate test file is deleted only when the
rest of the suite already executes every production arc (line-to-line transition, i.e.
branch-level coverage) it executes; ``gate`` restores the fewest candidates (greedy set
cover) that keep the suite's branch coverage exactly where it was.

    # 1. measure: one pytest process per test file, coverage.py per-test contexts
    python scripts/test_value_coverage.py collect OUT --tools-dir TOOLS --workers 8
    # 2. decide: scripts/test_value_audit.py --coverage-dir OUT ...

``collect`` needs ``coverage`` and ``pytest-cov`` importable; they are not project
dependencies, so install them into a separate directory and pass it as ``--tools-dir``
(``python -m pip install --target TOOLS coverage pytest-cov``). Only in-process coverage is
recorded: tests that drive the product through a subprocess, read repository artifacts, or
only run on Windows/macOS are invisible to it, which is why the audit protects those kinds.
"""
from __future__ import annotations

import argparse
import json
import os
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from array import array
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path

SKIP_PARTS = frozenset({"integration", "e2e", "docker"})
_PASSED_RE = re.compile(r"(\d+) passed")


def discover(repo_root: Path) -> list[str]:
    """The default suite, as ``scripts/run_tests_parallel.py`` discovers it."""
    out = []
    for path in (repo_root / "tests").rglob("test_*.py"):
        rel = path.relative_to(repo_root)
        if not SKIP_PARTS & set(rel.parts):
            out.append(rel.as_posix())
    return sorted(out)


def collect(repo_root: Path, out: Path, *, files: list[str] | None = None, workers: int = 8,
            tools_dir: Path | None = None, timeout: float = 900.0, python: str = sys.executable) -> None:
    """Run each test file alone under coverage; resumable (skips files already in results.jsonl)."""
    repo_root = repo_root.resolve()
    (out / "data").mkdir(parents=True, exist_ok=True)
    files = files or discover(repo_root)
    index = {f: i for i, f in enumerate(files)}
    results = out / "results.jsonl"
    done = set()
    if results.exists():
        done = {json.loads(line)["file"] for line in results.read_text(encoding="utf-8-sig").splitlines() if line.strip()}
    todo = [f for f in files if f not in done]
    random.Random(0).shuffle(todo)  # spread slow directories over the run
    rc_path = out / "coveragerc"
    rc_path.write_text(
        f"[run]\nbranch = True\nrelative_files = True\nsource = {repo_root}\n"
        "omit =\n    */tests/*\n    */node_modules/*\n    */.venv/*\n",
        encoding="utf-8",
    )
    home = out / "home"
    scratch = out / "scratch"
    home.mkdir(exist_ok=True)
    scratch.mkdir(exist_ok=True)
    lock = threading.Lock()

    def run(rel: str) -> None:
        tmp = tempfile.mkdtemp(prefix="t-", dir=scratch)
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": str(home), "TZ": "UTC",
            "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "PYTHONHASHSEED": "0", "PYTHONUTF8": "1",
            "TMPDIR": tmp, "PYTEST_DEBUG_TEMPROOT": tmp,
            "COVERAGE_FILE": str(out / "data" / f"c{index[rel]:05d}"),
        }
        if tools_dir:
            env["PYTHONPATH"] = str(tools_dir)
        cmd = [python, "-m", "pytest", rel, "-q", "-p", "no:cacheprovider", "-rfE",
               "--cov", "--cov-branch", "--cov-context=test", "--cov-report=", f"--cov-config={rc_path}"]
        start = time.monotonic()
        try:
            proc = subprocess.run(cmd, cwd=repo_root, env=env, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, text=True, errors="replace",
                                  timeout=timeout, start_new_session=True, check=False)
            rc, output = proc.returncode, proc.stdout
        except subprocess.TimeoutExpired:
            rc, output = 124, ""
        shutil.rmtree(tmp, ignore_errors=True)
        lines = output.strip().splitlines()
        row = {
            "file": rel, "idx": index[rel], "rc": rc, "wall": round(time.monotonic() - start, 2),
            "tail": lines[-1][-300:] if lines else "",
            "failed": [ln.split(" ", 1)[1].split(" - ")[0] for ln in lines if ln.startswith(("FAILED ", "ERROR "))],
        }
        with lock, results.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(row) + "\n")

    with ThreadPoolExecutor(workers) as pool:
        list(pool.map(run, todo))


@dataclass
class Evidence:
    """Production arcs each test file executed while its tests ran (not at import time)."""

    arcs: list[tuple[str, int, int]] = field(default_factory=list)
    by_file: dict[str, array] = field(default_factory=dict)
    measured: set[str] = field(default_factory=set)  # at least one test passed


def load(out: Path) -> Evidence:
    ev = Evidence()
    ids: dict[tuple[str, int, int], int] = {}
    for line in (out / "results.jsonl").read_text(encoding="utf-8-sig").splitlines():
        if not line.strip():
            continue
        row = json.loads(line)
        db = out / "data" / f"c{row['idx']:05d}"
        if not db.exists():
            continue
        match = _PASSED_RE.search(row.get("tail", ""))
        if match and int(match.group(1)) > 0:
            ev.measured.add(row["file"])
        con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        try:
            rows = con.execute(
                "select file.path, arc.fromno, arc.tono from arc join file on file.id = arc.file_id "
                "join context on context.id = arc.context_id where context.context != ''"
            ).fetchall()
        except sqlite3.DatabaseError:
            rows = []
        finally:
            con.close()
        found = set()
        for key in rows:
            i = ids.get(key)
            if i is None:
                i = ids[key] = len(ev.arcs)
                ev.arcs.append(key)
            found.add(i)
        ev.by_file[row["file"]] = array("I", sorted(found))
    return ev


@dataclass(frozen=True)
class Gate:
    restore: list[tuple[str, int]]  # (file, arcs it alone brings back), in greedy order
    lost_arcs: int  # production arcs only candidates execute
    unmeasured: list[str]  # candidates the evidence cannot judge (no passing test recorded)


def gate(candidates: set[str], evidence: Evidence) -> Gate:
    """Restore the fewest candidates so the survivors execute every arc the full suite did."""
    unmeasured = sorted(c for c in candidates if c not in evidence.measured)
    judged = candidates - set(unmeasured)
    kept = bytearray(len(evidence.arcs))
    for path, arcs in evidence.by_file.items():
        if path not in judged:
            for i in arcs:
                kept[i] = 1
    unique = {c: {i for i in evidence.by_file.get(c, ()) if not kept[i]} for c in judged}
    unique = {c: u for c, u in unique.items() if u}
    lost = set().union(*unique.values()) if unique else set()
    remaining = set(lost)
    restore: list[tuple[str, int]] = []
    while remaining:
        best = max(unique, key=lambda c: (len(unique[c] & remaining), c))
        gain = len(unique[best] & remaining)
        if not gain:
            break
        restore.append((best, gain))
        remaining -= unique.pop(best)
    return Gate(restore, len(lost), unmeasured)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="test_value_coverage", description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("collect", help="run the suite file by file under coverage")
    c.add_argument("out", type=Path)
    c.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parent.parent)
    c.add_argument("--tools-dir", type=Path)
    c.add_argument("--workers", type=int, default=8)
    c.add_argument("--files", type=Path, help="newline-separated test files (default: whole suite)")
    c.add_argument("--timeout", type=float, default=900.0)
    args = parser.parse_args(argv)
    files = args.files.read_text(encoding="utf-8-sig").split() if args.files else None
    collect(args.repo_root, args.out, files=files, workers=args.workers, tools_dir=args.tools_dir,
            timeout=args.timeout)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
