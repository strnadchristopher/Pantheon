"""Behavioral unit tests for ``scripts/test_value_audit.py``."""

from __future__ import annotations

import json
import sqlite3
from pathlib import Path

import pytest

from scripts import test_value_audit as audit


def _write(root: Path, rel: str, content: str) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")
    return path


def test_source_text_inspection_vs_tmp_path_read(tmp_path: Path) -> None:
    src_check = _write(
        tmp_path,
        "tests/agent/test_source_check.py",
        (
            "from pathlib import Path\n"
            "REPO_ROOT = Path(__file__).resolve().parents[2]\n"
            "def test_has_string():\n"
            "    text = (REPO_ROOT / 'agent' / 'foo.py').read_text()\n"
            "    assert 'def bar' in text\n"
        ),
    )
    real_io = _write(
        tmp_path,
        "tests/agent/test_tmp_read.py",
        (
            "from agent.foo import write_report\n"
            "def test_writes_file(tmp_path):\n"
            "    out = tmp_path / 'out.txt'\n"
            "    write_report(out)\n"
            "    assert out.read_text() == 'ok'\n"
        ),
    )
    m_src = audit.analyze_test_file(src_check, tmp_path)
    m_io = audit.analyze_test_file(real_io, tmp_path)
    assert m_src.has_src_inspect is True
    assert m_io.has_src_inspect is False


def test_detects_constructor_bypass_mock_echo_and_private_coupling(tmp_path: Path) -> None:
    whitebox = _write(
        tmp_path,
        "tests/gateway/test_bad_wiring.py",
        (
            '"""Regression for #99999."""\n'
            "from unittest.mock import MagicMock, patch\n"
            "from gateway.run import GatewayRunner, _private_helper\n"
            "def test_bypass():\n"
            "    runner = object.__new__(GatewayRunner)\n"
            "    runner._state = MagicMock()\n"
            "    runner._bus = MagicMock()\n"
            "    with patch('gateway.run.foo'):\n"
            "        runner._dispatch()\n"
            "    runner._state.assert_called_once()\n"
        ),
    )
    metrics = audit.analyze_test_file(whitebox, tmp_path)
    score, reasons, protection = audit.score_file(metrics, max_siblings=25, ci_refs=set())
    assert protection is None
    assert score >= 12
    assert "constructor_bypass" in reasons
    assert "mock_echo_assertions" in reasons
    assert "heavy_mocking" in reasons
    assert "single_issue_or_review_round" in reasons
    assert audit.classify_primary_category(reasons) == "whitebox_constructor_bypass"


def test_security_boundary_protection_is_word_accurate(tmp_path: Path) -> None:
    sec_file = _write(
        tmp_path,
        "tests/tools/test_browser_ssrf_guard.py",
        "from tools.browser import fetch\ndef test_blocks_metadata():\n    assert fetch('http://169.254.169.254') is None\n",
    )
    authority_file = _write(
        tmp_path,
        "tests/gateway/test_session_authority_micro.py",
        "from gateway.session_authority import A\ndef test_one():\n    a = A.__new__(A)\n    assert a._x is None\n",
    )
    llm_tokens_file = _write(
        tmp_path,
        "tests/agent/test_max_tokens_micro.py",
        "from agent.budget import calc\ndef test_one():\n    assert calc(1) == 1\n",
    )
    _, _, prot_sec = audit.score_file(audit.analyze_test_file(sec_file, tmp_path), 25, set())
    _, _, prot_auth = audit.score_file(audit.analyze_test_file(authority_file, tmp_path), 25, set())
    _, _, prot_tok = audit.score_file(audit.analyze_test_file(llm_tokens_file, tmp_path), 25, set())
    assert prot_sec == "security_boundary"
    assert prot_auth is None
    assert prot_tok is None


def test_ci_references_and_protected_dirs_never_pruned(tmp_path: Path) -> None:
    _write(
        tmp_path,
        ".github/workflows/tests.yml",
        "run: scripts/run_tests.sh tests/gateway/test_pinned_ci.py\n",
    )
    _write(
        tmp_path,
        "tests/gateway/test_pinned_ci.py",
        "def test_one():\n    assert True\n",
    )
    _write(
        tmp_path,
        "tests/e2e/test_real_flow.py",
        "def test_e2e():\n    assert True\n",
    )
    _write(
        tmp_path,
        "tests/perf_guards/test_scaling.py",
        "def test_scaling():\n    assert True\n",
    )

    audits, _ = audit.audit_repository(tmp_path, threshold=1)
    by_path = {a.metrics.rel_path: a for a in audits}
    assert by_path["tests/gateway/test_pinned_ci.py"].decision == "keep"
    assert by_path["tests/gateway/test_pinned_ci.py"].protection_reason == "ci_referenced"
    assert by_path["tests/e2e/test_real_flow.py"].decision == "keep"
    assert by_path["tests/e2e/test_real_flow.py"].protection_reason == "e2e_contract_or_ci_suite"
    assert by_path["tests/perf_guards/test_scaling.py"].decision == "keep"


def test_module_coverage_floor_retains_best_behavioral_test(tmp_path: Path) -> None:
    _write(
        tmp_path,
        "tests/pkg/test_mod_weak.py",
        (
            "from unittest.mock import MagicMock\n"
            "from mypkg.core import Engine\n"
            "def test_bypass():\n"
            "    e = Engine.__new__(Engine)\n"
            "    e._c = MagicMock()\n"
            "    e._run()\n"
            "    e._c.assert_called_once()\n"
        ),
    )
    _write(
        tmp_path,
        "tests/pkg/test_mod_better.py",
        (
            "from mypkg.core import Engine\n"
            "def test_one():\n    assert Engine().value == 1\n"
            "def test_two():\n    assert Engine().value != 2\n"
        ),
    )

    audits, summary = audit.audit_repository(tmp_path, threshold=3, enforce_module_floor=True)
    by_path = {a.metrics.rel_path: a for a in audits}
    assert by_path["tests/pkg/test_mod_better.py"].decision == "keep"
    assert by_path["tests/pkg/test_mod_better.py"].protection_reason == "module_coverage_floor"
    assert by_path["tests/pkg/test_mod_weak.py"].decision == "prune"
    assert summary.prod_modules_covered_after == 1


def test_transitive_import_closure_protects_absolute_and_relative_helpers(tmp_path: Path) -> None:
    # A comprehensive kept suite imports a micro helper test file via absolute import,
    # which in turn imports a sibling test file via relative import.
    tests_body = "\n".join(f"def test_case_{i}():\n    assert helper() == {i} or True\n" for i in range(12))
    _write(
        tmp_path,
        "tests/pkg/test_suite.py",
        f"from tests.pkg.test_helper_a import helper\n{tests_body}\n",
    )
    _write(
        tmp_path,
        "tests/pkg/test_helper_a.py",
        (
            "from .test_helper_b import base_val\n"
            "def helper():\n    return base_val()\n"
            "def test_tiny_a():\n    assert helper() == 1\n"
        ),
    )
    _write(
        tmp_path,
        "tests/pkg/test_helper_b.py",
        "def base_val():\n    return 1\ndef test_tiny_b():\n    assert base_val() == 1\n",
    )

    audits, _ = audit.audit_repository(tmp_path, threshold=1, enforce_module_floor=False)
    by_path = {a.metrics.rel_path: a for a in audits}
    assert by_path["tests/pkg/test_suite.py"].decision == "keep"
    assert by_path["tests/pkg/test_helper_a.py"].decision == "keep"
    # named by an import in a kept file: protected by reference (the import closure agrees)
    assert by_path["tests/pkg/test_helper_a.py"].protection_reason in {"repo_referenced", "transitive_test_import"}
    assert by_path["tests/pkg/test_helper_b.py"].decision == "keep"
    assert by_path["tests/pkg/test_helper_b.py"].protection_reason in {"repo_referenced", "transitive_test_import"}


def test_pytest_plugins_declaration_protects_referenced_test_module(tmp_path: Path) -> None:
    tests_body = "\n".join(f"def test_case_{i}():\n    assert {i} >= 0\n" for i in range(12))
    _write(
        tmp_path,
        "tests/pkg/test_consumer.py",
        f'pytest_plugins = ("tests.pkg.test_fixture_provider",)\n{tests_body}\n',
    )
    _write(
        tmp_path,
        "tests/pkg/test_fixture_provider.py",
        "def test_tiny_provider():\n    assert True\n",
    )

    audits, _ = audit.audit_repository(tmp_path, threshold=1, enforce_module_floor=False)
    by_path = {a.metrics.rel_path: a for a in audits}
    assert by_path["tests/pkg/test_consumer.py"].decision == "keep"
    assert by_path["tests/pkg/test_fixture_provider.py"].decision == "keep"
    assert by_path["tests/pkg/test_fixture_provider.py"].protection_reason in {
        "repo_referenced", "transitive_test_import"}


def test_cli_json_markdown_and_prune_dry_run_vs_apply(tmp_path: Path) -> None:
    repo = tmp_path / "repo"  # reports go outside the audited tree
    victim = _write(
        repo,
        "tests/pkg/test_banner_notice.py",
        (
            "from unittest.mock import MagicMock\n"
            "def test_only_mock():\n"
            "    m = MagicMock()\n"
            "    m()\n"
            "    m.assert_called_once()\n"
        ),
    )
    json_out = tmp_path / "out" / "audit.json"
    md_out = tmp_path / "out" / "audit.md"

    rc = audit.main([
        "--repo-root", str(repo),
        "--threshold", "4",
        "--json", str(json_out),
        "--markdown", str(md_out),
        "--prune",
    ])
    assert rc == 0
    assert victim.exists(), "dry-run must not delete files"
    payload = json.loads(json_out.read_text(encoding="utf-8"))
    assert payload["summary"]["pruned_files"] == 1
    assert "# Low-Value Test Audit Report" in md_out.read_text(encoding="utf-8")

    with pytest.raises(SystemExit):  # static scores alone may not delete anything
        audit.main(["--repo-root", str(repo), "--threshold", "4", "--prune", "--apply"])
    assert victim.exists()

    rc2 = audit.main([
        "--repo-root", str(repo),
        "--threshold", "4",
        "--prune",
        "--apply",
        "--static-only",
    ])
    assert rc2 == 0
    assert not victim.exists(), "--apply must delete files marked prune"
    assert audit.read_manifest(repo) == {"tests/pkg/test_banner_notice.py"}


def test_repo_references_and_coverage_blind_kinds_are_never_pruned(tmp_path: Path) -> None:
    weak = (
        "from unittest.mock import MagicMock\n"
        "def test_only_mock():\n"
        "    m = MagicMock()\n"
        "    m()\n"
        "    m.assert_called_once()\n"
    )
    _write(tmp_path, "tests/pkg/test_named_contract.py", weak)
    _write(tmp_path, "gateway/AGENTS.md", "The contract lives in tests/pkg/test_named_contract.py.\n")
    _write(tmp_path, "tests/pkg/test_dotted_contract.py", weak)
    _write(tmp_path, "tests/conftest.py", "# guarded by tests.pkg.test_dotted_contract\n")
    _write(tmp_path, "tests/pkg/test_spawns_cli.py", "import subprocess\n" + weak
           + "def test_cli():\n    assert subprocess.run(['hermes', '--version']).returncode == 0\n")
    _write(tmp_path, "tests/pkg/test_windows_only.py", "import pytest\n"
           "pytestmark = pytest.mark.platforms('windows')\n" + weak)
    _write(tmp_path, "tests/pkg/test_unreferenced.py", weak)
    # Tool caches name every collected test; they are not a reference (tmp_path is not a
    # git checkout, so the scorer walks the tree and would otherwise read them).
    _write(tmp_path, ".pytest_cache/v/cache/nodeids",
           '["tests/pkg/test_unreferenced.py::test_only_mock"]\n')

    audits, _ = audit.audit_repository(tmp_path, threshold=4, enforce_module_floor=False)
    why = {a.metrics.rel_path: (a.decision, a.protection_reason) for a in audits}
    assert why["tests/pkg/test_named_contract.py"] == ("keep", "repo_referenced")
    assert why["tests/pkg/test_dotted_contract.py"] == ("keep", "repo_referenced")
    assert why["tests/pkg/test_spawns_cli.py"] == ("keep", "subprocess_driven")
    assert why["tests/pkg/test_windows_only.py"] == ("keep", "foreign_os_only")
    assert why["tests/pkg/test_unreferenced.py"][0] == "prune"


def test_child_processes_via_helpers_and_tests_of_test_helpers_are_never_pruned(tmp_path: Path) -> None:
    weak_body = "    m = MagicMock()\n    m()\n    m.assert_called_once()\n"
    head = "from unittest.mock import MagicMock\n"
    # A conftest fixture and a helper module that start the product in a child process.
    _write(tmp_path, "tests/pkg/conftest.py",
           "import subprocess, sys\nimport pytest\n\n"
           "def _spawn():\n    return subprocess.Popen([sys.executable, '-m', 'gateway.run'])\n\n"
           "@pytest.fixture\ndef daemon():\n    yield _spawn()\n\n"
           "@pytest.fixture\ndef plain():\n    return 1\n")
    _write(tmp_path, "tests/pkg/_probe.py",
           "import subprocess\n\ndef observe_child():\n    return subprocess.run(['true'])\n\n"
           "def describe():\n    return 'x'\n")
    _write(tmp_path, "tests/pkg/test_uses_daemon.py", head + "def test_x(daemon):\n" + weak_body)
    _write(tmp_path, "tests/pkg/test_uses_plain_fixture.py", head + "def test_x(plain):\n" + weak_body)
    _write(tmp_path, "tests/pkg/test_observes_child.py",
           head + "from tests.pkg._probe import observe_child\ndef test_x():\n" + weak_body)
    _write(tmp_path, "tests/pkg/test_describes.py",
           head + "from tests.pkg._probe import describe\ndef test_x():\n" + weak_body)
    # A test whose subject is a helper under tests/ (coverage omits tests/).
    _write(tmp_path, "tests/pkg/test_probe.py",
           head + "from tests.pkg._probe import describe\ndef test_x():\n" + weak_body)

    audits, _ = audit.audit_repository(tmp_path, threshold=4, enforce_module_floor=False)
    why = {a.metrics.rel_path: (a.decision, a.protection_reason) for a in audits}
    assert why["tests/pkg/test_uses_daemon.py"] == ("keep", "subprocess_driven")
    assert why["tests/pkg/test_observes_child.py"] == ("keep", "subprocess_driven")
    assert why["tests/pkg/test_probe.py"] == ("keep", "test_helper_subject")
    assert why["tests/pkg/test_uses_plain_fixture.py"][0] == "prune"
    assert why["tests/pkg/test_describes.py"][0] == "prune"


def _coverage_run(root: Path, runs: dict[str, tuple[str, list[tuple[str, int, int]]]]) -> Path:
    """A ``test_value_coverage.py collect`` output dir: results.jsonl plus one arc DB per file."""
    out = root / "cov"
    (out / "data").mkdir(parents=True)
    rows = []
    for idx, (test, (tail, arcs)) in enumerate(runs.items()):
        con = sqlite3.connect(out / "data" / f"c{idx:05d}")
        con.executescript(
            "create table file (id integer primary key, path text);"
            "create table context (id integer primary key, context text);"
            "create table arc (file_id integer, context_id integer, fromno integer, tono integer);"
        )
        con.execute("insert into context values (1, ''), (2, ?)", (f"{test}::test_x|run",))
        paths = sorted({p for p, _, _ in arcs})
        con.executemany("insert into file values (?, ?)", list(enumerate(paths, 1)))
        for path, a, b in arcs:
            con.execute("insert into arc values (?, 2, ?, ?)", (paths.index(path) + 1, a, b))
        con.execute("insert into arc values (1, 1, 1, 2)" if paths else "select 1")  # import time
        con.commit()
        con.close()
        rows.append(json.dumps({"file": test, "idx": idx, "rc": 0, "tail": tail, "failed": []}))
    (out / "results.jsonl").write_text("\n".join(rows) + "\n")
    return out


def test_coverage_gate_keeps_the_fewest_candidates_that_hold_branch_coverage(tmp_path: Path) -> None:
    weak = "from unittest.mock import MagicMock\ndef test_x():\n    m = MagicMock()\n    m()\n    m.assert_called_once()\n"
    strong = "\n".join(f"def test_{i}():\n    assert {i} == {i}\n" for i in range(12))
    for name in ("a_dup", "b_unique", "c_unique_too", "d_also_unique", "e_skipped"):
        _write(tmp_path, f"tests/pkg/test_{name}.py", weak)
    _write(tmp_path, "tests/pkg/test_strong.py", strong)
    cov = _coverage_run(tmp_path, {
        "tests/pkg/test_strong.py": ("12 passed in 0.1s", [("mod.py", 1, 2), ("mod.py", 2, 3)]),
        # executes nothing the strong suite does not: prunable
        "tests/pkg/test_a_dup.py": ("1 passed in 0.1s", [("mod.py", 1, 2)]),
        # b and c both reach the 3->5 branch; c also reaches 5->6, so c alone suffices
        "tests/pkg/test_b_unique.py": ("1 passed in 0.1s", [("mod.py", 3, 5)]),
        "tests/pkg/test_c_unique_too.py": ("1 passed in 0.1s", [("mod.py", 3, 5), ("mod.py", 5, 6)]),
        # the only test of other.py
        "tests/pkg/test_d_also_unique.py": ("1 passed in 0.1s", [("other.py", 1, -1)]),
        # all skipped on this host: the evidence cannot judge it
        "tests/pkg/test_e_skipped.py": ("1 skipped in 0.1s", []),
    })

    audits, _ = audit.audit_repository(tmp_path, threshold=4, enforce_module_floor=False, coverage_dir=cov)
    why = {a.metrics.rel_path: (a.decision, a.protection_reason) for a in audits}
    assert why["tests/pkg/test_a_dup.py"] == ("prune", None)
    assert why["tests/pkg/test_b_unique.py"] == ("prune", None)
    assert why["tests/pkg/test_c_unique_too.py"] == ("keep", "coverage_unique")
    assert why["tests/pkg/test_d_also_unique.py"] == ("keep", "coverage_unique")
    assert why["tests/pkg/test_e_skipped.py"] == ("keep", "coverage_unmeasured")
    assert why["tests/pkg/test_strong.py"][0] == "keep"


def test_manifest_records_pruned_paths_and_drops_restored_ones(tmp_path: Path) -> None:
    audit.write_manifest(tmp_path, {"tests/a/test_gone.py", "tests/a/test_back.py"})
    _write(tmp_path, "tests/a/test_back.py", "def test_x():\n    assert 1\n")
    audit.write_manifest(tmp_path, audit.read_manifest(tmp_path))
    assert audit.read_manifest(tmp_path) == {"tests/a/test_gone.py"}
    assert (tmp_path / audit.MANIFEST).read_text().startswith("# Test files Pantheon deleted")


def test_keep_list_protects_tests_kept_on_mutation_evidence(tmp_path: Path) -> None:
    weak = "from unittest.mock import MagicMock\ndef test_x():\n    m = MagicMock()\n    m()\n    m.assert_called_once()\n"
    _write(tmp_path, "tests/pkg/test_caught_a_seeded_bug.py", weak)
    _write(tmp_path, "tests/pkg/test_other.py", weak)
    _write(tmp_path, audit.KEEP_LIST, "# evidence\ntests/pkg/test_caught_a_seeded_bug.py  # mod.py:3 cmp_swap\n")

    audits, _ = audit.audit_repository(tmp_path, threshold=4, enforce_module_floor=False)
    why = {a.metrics.rel_path: (a.decision, a.protection_reason) for a in audits}
    assert why["tests/pkg/test_caught_a_seeded_bug.py"] == ("keep", "evidence_keep")
    assert why["tests/pkg/test_other.py"][0] == "prune"
