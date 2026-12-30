"""A ratchet on how long the native desktop's functions are.

`where` finds code by the function it sits in, so one very long function wins searches it
should not and hides what is inside it. The numbers below are what the tree has today. They
may only go down: split a long function into named parts (one method per thing a user would
call it), then lower the number here so the gain is kept.
"""

from __future__ import annotations

import re
from importlib.machinery import SourceFileLoader
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
APP = REPO / "apps" / "desktop-gpui"

LONG = 150  # lines
# Recorded 2026-12-16 (perf/p4-structure, after rustfmt). Lower these when they improve; never raise them.
MAX_LONG_FUNCTIONS = 67
MAX_LONGEST_FUNCTION = 528

FUNCTION = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s")


def _where():
    # The one function parser the repo has: `where` splits every Rust file into items.
    return SourceFileLoader("gpui_where", str(REPO / "scripts" / "where")).load_module()


def long_functions(src: Path) -> list[tuple[int, str, int, str]]:
    """(lines, path, line, name) for every function of LONG lines or more, longest first."""
    where = _where()
    found = []
    for path in sorted(src.rglob("*.rs")):
        for line, name, text in where.chunks(path):
            lines = text.split("\n")
            head = next((l for l in lines if where.ITEMS[".rs"].match(l)), "")
            if FUNCTION.match(head) and len(lines) >= LONG:
                found.append((len(lines), str(path.relative_to(src)), line, name))
    return sorted(found, reverse=True)


def _verdict(found: list[tuple[int, str, int, str]]) -> list[str]:
    problems = []
    if len(found) > MAX_LONG_FUNCTIONS:
        problems.append(f"{len(found)} functions are {LONG} lines or longer; the recorded most is {MAX_LONG_FUNCTIONS}")
    if found and found[0][0] > MAX_LONGEST_FUNCTION:
        n, path, line, name = found[0]
        problems.append(f"{path}:{line} {name} is {n} lines; the recorded longest is {MAX_LONGEST_FUNCTION}")
    return problems


ADVICE = (
    "Split the function into named parts: one method per thing a user would call it "
    "(the key bindings, the overlay layers, the window backdrop), calls in the same order. "
    "When a number improves, lower MAX_LONG_FUNCTIONS / MAX_LONGEST_FUNCTION in tests/scripts/test_gpui_structure.py."
)


def test_no_new_long_function_and_none_longer_than_recorded():
    found = long_functions(APP / "src")
    problems = _verdict(found)
    assert not problems, "\n".join(problems) + "\nLongest now:\n" + "\n".join(
        f"  {n:4d} {p}:{l} {name}" for n, p, l, name in found[:5]) + "\n" + ADVICE


def test_the_recorded_numbers_are_not_slack():
    # A number left above what the tree has lets the next long function in unnoticed.
    found = long_functions(APP / "src")
    assert len(found) == MAX_LONG_FUNCTIONS and found[0][0] == MAX_LONGEST_FUNCTION, (
        f"the tree has {len(found)} long functions, longest {found[0][0]}: lower the recorded numbers to match")


def test_a_700_line_function_fails_the_ratchet(tmp_path: Path):
    src = tmp_path / "src"
    src.mkdir()
    body = "\n".join(f"    let v{i} = {i};" for i in range(698))
    (src / "big.rs").write_text(f"pub fn huge() {{\n{body}\n}}\n")
    problems = _verdict(long_functions(src) + long_functions(APP / "src"))
    assert any("big.rs:1" in p and "700 lines" in p for p in problems), problems


def test_a_function_under_the_limit_is_not_counted(tmp_path: Path):
    src = tmp_path / "src"
    src.mkdir()
    body = "\n".join(f"    let v{i} = {i};" for i in range(100))
    (src / "ok.rs").write_text(f"pub fn fine() {{\n{body}\n}}\n")
    assert long_functions(src) == []
