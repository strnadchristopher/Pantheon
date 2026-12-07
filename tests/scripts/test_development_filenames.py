"""Development filenames describe the code rather than an issue identifier."""

from scripts.ci.check_development_filenames import main, path_findings
from tests.scripts.test_code_health import _commit, _git, _repo


def test_subject_names_and_issue_prefixes():
    assert path_findings("utils/misc.py")
    assert path_findings("utils/helpers/__init__.py")
    assert path_findings("tests/agent/test_89315_cache.py")
    assert not path_findings("utils/files.py")
    assert not path_findings("tests/agent/test_413_compression.py")
    assert not path_findings("gateway/helpers.py")


def test_new_names_fail_and_base_debt_passes(tmp_path, capsys):
    repo, _ = _repo(tmp_path)
    base = _commit(repo, {"utils/misc.py": "value = 1\n"})
    (repo / "utils/misc.py").write_text("value = 2\n", encoding="utf-8")
    (repo / "utils/shared.py").write_text("value = 3\n", encoding="utf-8")
    (repo / "tests").mkdir()
    (repo / "tests/test_89315_cache.py").write_text("def test_cache(): pass\n", encoding="utf-8")
    assert main(repo, base, None) == 1
    out = capsys.readouterr().out
    assert "utils/misc.py" not in out
    assert "utils/shared.py: Name the utility module" in out
    assert "tests/test_89315_cache.py: Name the test file" in out
    _git(repo, "add", ".")
    _git(repo, "commit", "-m", "violations")
    assert main(repo, base, "HEAD") == 1


def test_memory_provider_belongs_in_a_standalone_repo(tmp_path, capsys):
    repo, base = _repo(tmp_path)
    _commit(repo, {
        "plugins/memory/config_schema.py": "value = 1\n",
        "plugins/memory/_helpers/__init__.py": "",
    })
    assert main(repo, base, None) == 0

    _commit(repo, {"plugins/memory/third-party/plugin.yml": "name: third-party\n"})
    assert main(repo, base, "HEAD") == 1
    assert "Move the memory provider to a standalone plugin repository" in capsys.readouterr().out

    _commit(repo, {"plugins/memory/no_manifest/__init__.py": "from agent.memory_provider import MemoryProvider\n"})
    assert main(repo, base, "HEAD") == 1
    assert "plugins/memory/no_manifest/__init__.py: Move the memory provider" in capsys.readouterr().out
