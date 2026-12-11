"""Portable typing syntax remains importable on Hermes's Python floor."""

import sys

import pytest

from tests.scripts.test_code_health import _repo, _verdict


@pytest.mark.skipif(sys.version_info < (3, 12), reason="Older Python rejects PEP 695 during parsing")
def test_python_311_typing_syntax_and_replacement(tmp_path, capsys):
    repo, base = _repo(tmp_path)
    clean = "from typing import TypeAlias\n\nNames: TypeAlias = list[str]\n"
    code, out = _verdict(repo, base, {"pkg/aliases.py": clean}, capsys)
    assert code == 0, out

    new = "type Names = list[str]\n\ndef identity[T](value: T) -> T:\n    return value\n"
    code, out = _verdict(repo, base, {"pkg/aliases.py": new}, capsys)
    assert code == 1
    assert "pkg/aliases.py:1  HX020" in out
    assert "pkg/aliases.py:3  HX020" in out
    assert "typing.TypeAlias, TypeVar, and Generic" in out
