"""New utility helpers are imported directly from the subject module."""

from tests.scripts.test_code_health import _commit, _repo, _verdict


def test_new_facade_reexport_fails_and_existing_exports_survive(tmp_path, capsys):
    repo, _ = _repo(tmp_path)
    base = _commit(repo, {"utils/__init__.py": "from utils.files import read_file\n"})
    clean = {"utils/files.py": "def read_file():\n    return ''\n"}
    code, out = _verdict(repo, base, clean, capsys)
    assert code == 0, out
    changed = {**clean, "utils/__init__.py": "from utils.files import read_file\nfrom utils.files import write_file\n"}
    code, out = _verdict(repo, base, changed, capsys)
    assert code == 1
    assert "utils/__init__.py:2  HX019" in out
    assert "import the helper from its subject module" in out
