#!/usr/bin/env python3
"""AST-based low-value test analyzer and pruner for Hermes Agent.

Scores every ``tests/**/test_*.py`` file (and its individual ``test_*``
functions) using objective, deterministic static signals:

Low-value signals (increase prune score):
  - ``zero_tests``: file defines no ``test_*`` functions
  - ``source_text_inspection``: reads repository source files via
    ``inspect.getsource``, ``ast.parse``, or ``.read_text()`` anchored on
    repo roots rather than exercising runtime behavior
  - ``constructor_bypass``: bypasses ``__init__`` via ``Cls.__new__(Cls)`` or
    ``object.__new__(Cls)`` to hand-wire private object internals
  - ``mock_dominated`` / ``mock_echo_assertions`` / ``fake_scaffolding``:
    heavy ``MagicMock``/``AsyncMock``/``patch``/``monkeypatch``/``SimpleNamespace``
    density per test or assertions predominantly checking mock call traces
  - ``private_internal_coupling``: high density of private ``._attr`` accesses
    or direct imports of private ``_symbol`` helpers per test
  - ``micro_fragmented_file``: tiny 1-4 test micro-files fragmenting coverage
  - ``single_issue_or_review_round``: one-off PR/issue/review-round micro-test
  - ``redundant_target_cluster``: targets production modules already covered by
    many other test files
  - ``cosmetic_telemetry_or_retired_topic`` / ``log_or_stdout_only`` /
    ``trivial_assertions_only``: non-core UI wording, telemetry counters,
    retired-plugin tombstones, or log-only/tautological assertions

High-value protections & credits (preserve real signal):
  - Hard-protected: CI/script/workflow-referenced tests, ``tests/e2e/``,
    ``tests/contracts/``, ``tests/conformance/``, ``tests/docker/``,
    ``tests/ci/``, security/sandbox/auth/secret/approval boundary tests, and
    comprehensive behavioral suites (>=10 tests, low mock/private density)
  - Behavioral value credits: real SQLite persistence, real HTTP/socket I/O,
    real subprocess execution, OS-native I/O tests, solid unit suites
  - Per-module coverage floor: retains at least the highest-value behavioral
    test file for every tested production module (unless purely zero-value)
  - Transitive import closure: never prunes a test file imported or referenced
    by any kept test file

Usage:
    python3 scripts/test_value_audit.py --summary
    python3 scripts/test_value_audit.py --threshold 5 --json audit.json --markdown audit.md
    python3 scripts/test_value_audit.py --threshold 5 --prune --apply
"""

from __future__ import annotations

import argparse
import ast
import collections
import functools
import json
import re
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path

# ── Pattern tables ───────────────────────────────────────────────────────────

_TEST_FILE_REF_RE = re.compile(r"tests/[a-zA-Z0-9_/.-]*test_[a-zA-Z0-9_]+\.py")

_SECURITY_PATH_RE = re.compile(
    r"(?:^|[/_])("
    r"security|sandbox\w*|inject\w*|ssrf|travers\w*|symlink\w*|secret\w*|redact\w*|"
    r"auth(?:n|z|entic\w*|oriz\w*|ed|ing|_(?!ority))?|reauth\w*|oauth\w*|"
    r"(?:auth|oauth|unlock|bearer|static|csrf|session|refresh|access|api|runtime)_token\w*|"
    r"csrf|xss|acl\w*|confin\w*|escap\w*|allowlist\w*|blocklist\w*|denylist\w*|"
    r"permiss\w*|vault\w*|approval\w*|danger\w*|untrust\w*|shell_quote|command_guard|"
    r"path_guard|keychain\w*|encrypt\w*|hmac|webhook_verif\w*|bwrap|"
    r"(?:profile|home|subprocess|tenant|cross_profile)_isolation|cross_profile|"
    r"profile_scope|secret_scope|rate_limit\w*|origin_guard|cookie\w*|cors|csp|"
    r"socket_ticket\w*|file_ticket\w*|jwt|tls|ssl|prompt_injection|exfil\w*"
    r")(?:[/_.]|$)",
    re.IGNORECASE,
)

_COSMETIC_OR_RETIRED_RE = re.compile(
    r"(shared_metrics|telemetry|left_core|banner|wording|copy|hint|notice|tooltip|label|"
    r"spinner|emoji|color|ansi|progress_bar|status_line|deprecation|retired_shim|"
    r"legacy_|compat_|migration_hint|help_text|docstring|log_message|warning_once|"
    r"greptile|round_guards|pin_wiring|_wiring$|_notice$|_hint$)",
    re.IGNORECASE,
)

_ISSUE_OR_ROUND_DOC_RE = re.compile(
    r"(#\d{4,6}|HADESK-\d+|issue\s*#?\d+|PR\s*#?\d+|Greptile|review\s+round|regression)",
    re.IGNORECASE,
)

_ISSUE_OR_ROUND_STEM_RE = re.compile(
    r"_(regression|fix|fixes|bug|issue|round_guards|wiring|compat|shim|notice|hint|log)\b",
    re.IGNORECASE,
)

_REAL_DB_RE = re.compile(
    r"\b(sqlite3\.connect|open_persistence|SessionDB|StateDB|open_store|HermesState)\b"
)
_REAL_NET_RE = re.compile(
    r"\b(TestClient|asyncio\.start_server|HTTPServer|ThreadingHTTPServer|"
    r"aiohttp\.web|socket\.socket|AF_UNIX|websockets\.serve)\b"
)
_REAL_SUBPROC_RE = re.compile(
    r"\b(subprocess\.(?:run|Popen|check_output|check_call)|"
    r"create_subprocess_exec|create_subprocess_shell|bwrap)\b"
)
# A ``platforms(...)`` marker that names only Windows and/or macOS: those tests never run on
# the Linux host that collects coverage, so coverage cannot judge them.
_FOREIGN_OS_MARK_RE = re.compile(
    r"platforms\(\s*(?:['\"](?:windows|macos)['\"]\s*,?\s*)+(?:arch[^)]*)?\)"
)
_CAP_FIXTURE_RE = re.compile(r"\b(caplog|capsys|capfd)\b")
_FAKE_CLASS_RE = re.compile(r"^_?(Fake|Dummy|Stub|Mock|Null|Noop|NoOp)")

_REPO_ROOT_NAMES = frozenset({
    "__file__", "REPO_ROOT", "_REPO", "_ROOT", "ROOT", "PROJECT_ROOT", "REPO", "_REPO_ROOT",
})
_TMP_NAMES = frozenset({"tmp_path", "tmpdir", "tmp_dir", "temp_dir", "tmpdir_factory"})
_MOCK_CONSTRUCTORS = frozenset({
    "MagicMock", "AsyncMock", "Mock", "SimpleNamespace", "NonCallableMock", "PropertyMock",
})
_MOCK_ASSERT_PREFIXES = (
    "assert_called", "assert_not_called", "assert_any_call", "assert_has_calls",
)
_TRIVIAL_CALL_NAMES = frozenset({"isinstance", "hasattr", "callable", "issubclass"})

_PROTECTED_DIR_PREFIXES = (
    "tests/e2e/",
    "tests/contracts/",
    "tests/conformance/",
    "tests/docker/",
    "tests/ci/",
    "tests/perf_guards/",
)

_STDLIB_AND_THIRD_PARTY = frozenset({
    "__future__", "abc", "aiohttp", "anyio", "argparse", "ast", "asyncio", "base64",
    "bisect", "builtins", "click", "codecs", "collections", "concurrent", "configparser",
    "contextlib", "copy", "csv", "ctypes", "dataclasses", "datetime", "decimal", "difflib",
    "email", "enum", "errno", "fastapi", "fcntl", "fnmatch", "fractions", "freezegun",
    "functools", "gc", "glob", "grp", "gzip", "hashlib", "heapq", "hmac", "html", "http",
    "httpx", "hypothesis", "importlib", "inspect", "io", "ipaddress", "itertools", "json",
    "linecache", "locale", "logging", "math", "mimetypes", "multiprocessing", "operator",
    "os", "pathlib", "pickle", "platform", "plistlib", "posixpath", "pprint", "prompt_toolkit",
    "pty", "pwd", "pydantic", "pytest", "queue", "random", "re", "requests", "respx", "rich",
    "ruamel", "runpy", "secrets", "select", "selectors", "shlex", "shutil", "signal",
    "socket", "sqlite3", "ssl", "starlette", "stat", "statistics", "string", "struct",
    "subprocess", "sys", "sysconfig", "tarfile", "tempfile", "termios", "tests", "textwrap",
    "threading", "time", "tokenize", "tomllib", "traceback", "trio", "types", "typing",
    "unicodedata", "unittest", "urllib", "urllib3", "uuid", "warnings", "weakref", "yaml",
    "zipfile", "zlib",
})


# ── Data models ──────────────────────────────────────────────────────────────

@dataclass(frozen=True)
class FunctionSignal:
    name: str
    lineno: int
    is_async: bool
    n_asserts: int
    n_mock_asserts: int
    n_mocks: int
    n_priv: int
    uses_dunder_new: bool
    is_source_inspect: bool
    is_trivial_assert: bool
    low_value_reasons: tuple[str, ...] = ()


@dataclass(frozen=True)
class FileMetrics:
    rel_path: str
    n_lines: int
    n_tests: int
    n_asserts: int
    n_mock_asserts: int
    n_trivial_asserts: int
    n_mocks: int
    n_fakes: int
    n_priv: int
    n_priv_imports: int
    n_dunder_new: int
    has_src_inspect: bool
    has_real_db: bool
    has_real_net: bool
    has_real_subproc: bool
    has_issue_ref: bool
    has_cap_only: bool
    is_os_marked: bool
    is_low_topic: bool
    prod_modules: tuple[str, ...]
    imported_test_paths: tuple[str, ...]
    functions: tuple[FunctionSignal, ...] = ()
    syntax_error: bool = False
    has_foreign_os_tests: bool = False
    # The file's subject is a helper module under tests/ (coverage omits tests/).
    has_helper_subject: bool = False


@dataclass
class FileAudit:
    metrics: FileMetrics
    max_module_siblings: int
    score: int
    primary_category: str
    reasons: list[str]
    decision: str  # "keep" or "prune"
    protection_reason: str | None = None


@dataclass(frozen=True)
class AuditSummary:
    threshold: int
    total_files: int
    kept_files: int
    pruned_files: int
    pruned_file_pct: float
    total_tests: int
    kept_tests: int
    pruned_tests: int
    pruned_test_pct: float
    total_loc: int
    kept_loc: int
    pruned_loc: int
    pruned_loc_pct: float
    prod_modules_total: int
    prod_modules_covered_after: int
    prod_module_coverage_pct: float
    kept_os_marked_files: int
    category_counts: dict[str, int] = field(default_factory=dict)
    protection_counts: dict[str, int] = field(default_factory=dict)
    directory_breakdown: dict[str, dict[str, int]] = field(default_factory=dict)


# ── CI reference discovery ───────────────────────────────────────────────────

def collect_ci_referenced_tests(repo_root: Path) -> set[str]:
    """Collect every ``tests/.../test_*.py`` path explicitly referenced in CI or scripts."""
    refs: set[str] = set()
    skip_names = {"run_tests_slice_weights.json", "test_value_audit.py"}
    for entry in (".github", "scripts", "justfile", "pyproject.toml"):
        target = repo_root / entry
        if not target.exists():
            continue
        paths = [target] if target.is_file() else [p for p in target.rglob("*") if p.is_file()]
        for path in paths:
            if path.name in skip_names or "__pycache__" in path.parts:
                continue
            text = path.read_text(encoding="utf-8-sig", errors="replace")
            for match in _TEST_FILE_REF_RE.findall(text):
                refs.add(match)
    return refs


# Files whose test-path mentions are bookkeeping, not a statement that the test matters.
_REFERENCE_SKIP_NAMES = frozenset({
    "run_tests_slice_weights.json", "test_durations.json", "test_value_audit.py",
    "pantheon-pruned-tests.txt", "io_guard_allowlist.txt", "test_value_keep.txt",
})
_REFERENCE_SKIP_DIRS = frozenset({
    "node_modules", "__pycache__", ".git", ".pytest_cache", ".mypy_cache", ".ruff_cache",
    ".hypothesis", ".venv", "venv", ".tox", "target",
})
_REFERENCE_SUFFIXES = (
    ".py", ".md", ".mdx", ".txt", ".toml", ".yml", ".yaml", ".sh", ".cfg", ".ini", ".rs", ".ts",
    ".tsx", ".mjs", ".cjs", ".js", ".ps1", "",
)


def collect_repo_referenced_tests(repo_root: Path, test_paths: set[str]) -> dict[str, set[str]]:
    """Map test file -> the other repo files that name it (by path or dotted module).

    A test that production code, a conftest, AGENTS.md, docs or another test names is
    somebody's documented contract ("see tests/x/test_y.py"), so it is never pruned.
    """
    try:
        import subprocess

        listed = subprocess.run(
            ["git", "-C", str(repo_root), "ls-files", "-z"], capture_output=True, check=True, timeout=120,
        ).stdout.decode("utf-8", "replace").split("\0")
        candidates = [repo_root / rel for rel in listed if rel]
    except (OSError, subprocess.SubprocessError):
        candidates = []
    if not candidates:  # not a checkout (or an untracked directory inside one)
        candidates = [p for p in repo_root.rglob("*") if p.is_file() and ".git" not in p.parts]
    dotted = {p[:-3].replace("/", "."): p for p in test_paths}
    dotted_re = re.compile(r"\btests(?:\.[A-Za-z0-9_]+)*\.test_[A-Za-z0-9_]+\b")
    refs: dict[str, set[str]] = collections.defaultdict(set)
    for path in candidates:
        if path.name in _REFERENCE_SKIP_NAMES or path.suffix not in _REFERENCE_SUFFIXES:
            continue
        # Tool caches (only seen in the non-git fallback): pytest's nodeids cache names
        # every collected test and would protect all of them.
        if not _REFERENCE_SKIP_DIRS.isdisjoint(path.relative_to(repo_root).parts):
            continue
        try:
            if path.stat().st_size > 2_000_000:
                continue
            raw = path.read_bytes()
        except OSError:
            continue
        if b"\0" in raw[:8192]:  # binary (databases, archives)
            continue
        text = raw.decode("utf-8-sig", errors="replace")
        rel = path.relative_to(repo_root).as_posix()
        for match in set(_TEST_FILE_REF_RE.findall(text)):
            if match in test_paths and match != rel:
                refs[match].add(rel)
        if "tests." in text:
            for match in set(dotted_re.findall(text)):
                target = dotted.get(match)
                if target and target != rel:
                    refs[target].add(rel)
    return refs


# ── AST helpers ──────────────────────────────────────────────────────────────

def _expr_has_name(node: ast.AST, names: frozenset[str]) -> bool:
    for child in ast.walk(node):
        if isinstance(child, ast.Name) and child.id in names:
            return True
    return False


def _expr_references_repo_source(node: ast.AST) -> bool:
    if _expr_has_name(node, _TMP_NAMES):
        return False
    if _expr_has_name(node, _REPO_ROOT_NAMES):
        return True
    for child in ast.walk(node):
        if isinstance(child, ast.Attribute) and child.attr == "parents":
            return True
        if isinstance(child, ast.Constant) and isinstance(child.value, str):
            val = child.value
            if val.endswith((".py", ".ts", ".tsx", ".sh", ".yml", ".yaml")) and "/" in val:
                return True
    return False


def _is_source_inspect_call(node: ast.Call) -> bool:
    fn = node.func
    if isinstance(fn, ast.Attribute):
        if fn.attr in ("getsource", "getsourcelines"):
            return True
        if fn.attr == "read_text" and _expr_references_repo_source(fn.value):
            return True
        if fn.attr == "parse" and isinstance(fn.value, ast.Name) and fn.value.id == "ast":
            return bool(node.args and _expr_references_repo_source(node.args[0]))
        if fn.attr == "generate_tokens":
            return True
    elif isinstance(fn, ast.Name) and fn.id == "open" and node.args:
        if _expr_references_repo_source(node.args[0]):
            return True
    return False


def _is_mock_or_patch_call(node: ast.Call) -> bool:
    fn = node.func
    if isinstance(fn, ast.Name):
        return fn.id in _MOCK_CONSTRUCTORS or fn.id == "patch"
    if isinstance(fn, ast.Attribute):
        if fn.attr in ("setattr", "delattr", "object", "dict"):
            if isinstance(fn.value, ast.Name) and fn.value.id in ("monkeypatch", "patch", "mock"):
                return True
        if fn.attr in _MOCK_CONSTRUCTORS:
            return True
    return False


def _is_trivial_assert(node: ast.Assert) -> bool:
    test = node.test
    if isinstance(test, ast.Call) and isinstance(test.func, ast.Name):
        return test.func.id in _TRIVIAL_CALL_NAMES
    if isinstance(test, ast.UnaryOp) and isinstance(test.op, ast.Not):
        if isinstance(test.operand, ast.Call) and isinstance(test.operand.func, ast.Name):
            return test.operand.func.id in _TRIVIAL_CALL_NAMES
    if isinstance(test, ast.Compare) and len(test.ops) == 1:
        op = test.ops[0]
        if isinstance(op, (ast.Is, ast.IsNot)) and isinstance(test.comparators[0], ast.Constant):
            return test.comparators[0].value is None and isinstance(test.left, ast.Name)
    return False


def _analyze_function(node: ast.FunctionDef | ast.AsyncFunctionDef) -> FunctionSignal:
    n_asserts = 0
    n_mock_asserts = 0
    n_trivial = 0
    n_mocks = 0
    n_priv = 0
    uses_dunder_new = False
    is_src_inspect = False

    for child in ast.walk(node):
        if isinstance(child, ast.Assert):
            n_asserts += 1
            if _is_trivial_assert(child):
                n_trivial += 1
        elif isinstance(child, ast.Attribute):
            if child.attr == "__new__":
                uses_dunder_new = True
            elif child.attr.startswith("_") and not child.attr.startswith("__"):
                n_priv += 1
        elif isinstance(child, ast.Call):
            if _is_source_inspect_call(child):
                is_src_inspect = True
            if _is_mock_or_patch_call(child):
                n_mocks += 1
            if isinstance(child.func, ast.Attribute):
                if child.func.attr in ("raises", "warns"):
                    n_asserts += 1
                elif child.func.attr.startswith(_MOCK_ASSERT_PREFIXES):
                    n_mock_asserts += 1
                    n_asserts += 1

    reasons: list[str] = []
    if is_src_inspect:
        reasons.append("source_text_inspection")
    if uses_dunder_new:
        reasons.append("constructor_bypass")
    if n_mock_asserts > 0 and n_mock_asserts * 2 >= max(n_asserts, 1):
        reasons.append("mock_echo_assertions")
    if n_asserts > 0 and n_trivial / n_asserts >= 0.6:
        reasons.append("trivial_assertions")
    if n_mocks >= 4:
        reasons.append("heavy_mocking")
    if n_priv >= 5:
        reasons.append("private_coupling")

    return FunctionSignal(
        name=node.name,
        lineno=node.lineno,
        is_async=isinstance(node, ast.AsyncFunctionDef),
        n_asserts=n_asserts,
        n_mock_asserts=n_mock_asserts,
        n_mocks=n_mocks,
        n_priv=n_priv,
        uses_dunder_new=uses_dunder_new,
        is_source_inspect=is_src_inspect,
        is_trivial_assert=bool(n_asserts > 0 and n_trivial / n_asserts >= 0.6),
        low_value_reasons=tuple(reasons),
    )


def _resolve_relative_test_imports(
    node: ast.ImportFrom, rel_path: str
) -> set[str]:
    base = Path(rel_path).parent
    for _ in range(max(node.level - 1, 0)):
        base = base.parent
    resolved: set[str] = set()
    mod = node.module or ""
    if mod:
        target = base / mod.replace(".", "/")
        if target.name.startswith("test_"):
            resolved.add(target.with_suffix(".py").as_posix())
    for alias in node.names:
        if alias.name.startswith("test_"):
            sub = (base / mod.replace(".", "/") / alias.name) if mod else (base / alias.name)
            resolved.add(sub.with_suffix(".py").as_posix())
    return resolved


def _extract_pytest_plugin_tests(tree: ast.AST) -> set[str]:
    """Extract ``tests....test_*`` module paths declared via ``pytest_plugins``."""
    plugins: set[str] = set()
    for node in ast.walk(tree):
        if not isinstance(node, ast.Assign):
            continue
        if not any(isinstance(t, ast.Name) and t.id == "pytest_plugins" for t in node.targets):
            continue
        for child in ast.walk(node.value):
            if isinstance(child, ast.Constant) and isinstance(child.value, str):
                if child.value.startswith("tests.") and ".test_" in child.value:
                    plugins.add(child.value.replace(".", "/") + ".py")
    return plugins


def _extract_imports(
    tree: ast.AST, rel_path: str, text: str
) -> tuple[set[str], set[str], int]:
    prod_mods: set[str] = set()
    imported_tests: set[str] = _extract_pytest_plugin_tests(tree)
    priv_imports = 0

    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom):
            if node.level > 0:
                imported_tests.update(_resolve_relative_test_imports(node, rel_path))
                continue
            if not node.module:
                continue
            if ".test_" in node.module or node.module.startswith("tests."):
                if ".test_" in node.module:
                    imported_tests.add(node.module.replace(".", "/") + ".py")
                for alias in node.names:
                    if alias.name.startswith("test_"):
                        imported_tests.add(
                            f"{node.module.replace('.', '/')}/{alias.name}.py"
                        )
            top = node.module.split(".")[0]
            if top not in _STDLIB_AND_THIRD_PARTY:
                prod_mods.add(node.module)
                for alias in node.names:
                    if alias.name.startswith("_") and not alias.name.startswith("__"):
                        priv_imports += 1
        elif isinstance(node, ast.Import):
            for alias in node.names:
                if ".test_" in alias.name:
                    imported_tests.add(alias.name.replace(".", "/") + ".py")
                top = alias.name.split(".")[0]
                if top not in _STDLIB_AND_THIRD_PARTY:
                    prod_mods.add(alias.name)

    if rel_path.startswith("tests/ci/"):
        for ref in _TEST_FILE_REF_RE.findall(text):
            if ref != rel_path:
                imported_tests.add(ref)

    return prod_mods, imported_tests, priv_imports


def _module_uses_repo_source_read(tree: ast.AST) -> bool:
    """Detect module-level or helper-level source-text reads of repository files."""
    repo_vars: set[str] = set(_REPO_ROOT_NAMES)
    for node in ast.walk(tree):
        if isinstance(node, ast.Assign) and _expr_references_repo_source(node.value):
            for target in node.targets:
                if isinstance(target, ast.Name):
                    repo_vars.add(target.id)

    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        if _is_source_inspect_call(node):
            return True
        fn = node.func
        if isinstance(fn, ast.Attribute) and fn.attr == "read_text":
            if _expr_has_name(fn.value, frozenset(repo_vars)) and not _expr_has_name(
                fn.value, _TMP_NAMES
            ):
                return True
    return False


_CHILD_PROC_RE = re.compile(
    r"\b(subprocess\.(?:run|Popen|check_output|check_call)|create_subprocess_exec|"
    r"create_subprocess_shell|bwrap|multiprocessing|os\.fork|pexpect)\b"
)


@functools.lru_cache(maxsize=None)
def _child_process_names(path: Path) -> frozenset[str]:
    """Top-level functions/classes of a helper module that start a child process,
    directly or by calling another such name in the same module."""
    try:
        text = path.read_text(encoding="utf-8-sig", errors="replace")
        tree = ast.parse(text)
    except (OSError, SyntaxError, ValueError):
        return frozenset()
    lines = text.splitlines()
    defs = {
        n.name: n for n in tree.body
        if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef))
    }
    spawning = {
        name for name, n in defs.items()
        if _CHILD_PROC_RE.search("\n".join(lines[n.lineno - 1:n.end_lineno]))
    }
    calls = {
        name: {c.func.id for c in ast.walk(n) if isinstance(c, ast.Call) and isinstance(c.func, ast.Name)}
        for name, n in defs.items()
    }
    changed = True
    while changed:
        changed = False
        for name, called in calls.items():
            if name not in spawning and called & spawning:
                spawning.add(name)
                changed = True
    return frozenset(spawning)


def _resolve_test_helper(repo_root: Path, rel_path: str, node: ast.ImportFrom) -> Path | None:
    if node.level:
        base = (repo_root / rel_path).parent
        for _ in range(node.level - 1):
            base = base.parent
    elif node.module and node.module.split(".")[0] == "tests":
        base = repo_root
    else:
        return None
    stem = base / (node.module or "").replace(".", "/") if node.module else base
    for cand in (stem.with_suffix(".py"), stem / "__init__.py"):
        if cand.is_file() and cand != repo_root / rel_path:
            return cand
    return None


def _coverage_blind_helpers(tree: ast.AST, rel_path: str, repo_root: Path) -> tuple[bool, bool]:
    """(drives a child process through a tests/ helper or conftest fixture,
    tests a helper module under tests/ itself).

    Coverage is collected in-process with tests/ omitted, so it sees neither what a child
    process (e.g. a real ``gateway.run`` started by a ``daemon`` fixture) executes nor the
    helper modules under tests/ that some tests exist to check.
    """
    stem = Path(rel_path).stem.removeprefix("test_")
    spawns = False
    helper_subject = rel_path.startswith(("tests/fixtures/", "tests/_fixtures/"))
    for node in ast.walk(tree):
        if not isinstance(node, ast.ImportFrom):
            continue
        helper = _resolve_test_helper(repo_root, rel_path, node)
        if helper is None:
            continue
        if helper.stem.lstrip("_") == stem and not helper.stem.startswith(("test_", "conftest")):
            helper_subject = True
        if {a.name for a in node.names} & _child_process_names(helper):
            spawns = True
    if not spawns:
        params = {
            a.arg for n in ast.walk(tree) if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))
            for a in (*n.args.posonlyargs, *n.args.args, *n.args.kwonlyargs)
        }
        directory = (repo_root / rel_path).parent
        while params and directory != repo_root and repo_root in directory.parents:
            conftest = directory / "conftest.py"
            if conftest.is_file() and params & _child_process_names(conftest):
                spawns = True
                break
            directory = directory.parent
    return spawns, helper_subject


def analyze_test_file(path: Path, repo_root: Path) -> FileMetrics:
    """Parse a single test file and extract AST & behavioral metrics."""
    rel = path.relative_to(repo_root).as_posix()
    text = path.read_text(encoding="utf-8-sig", errors="replace")
    n_lines = len(text.splitlines())

    try:
        tree = ast.parse(text, filename=rel)
    except SyntaxError:
        return FileMetrics(
            rel_path=rel, n_lines=n_lines, n_tests=0, n_asserts=0,
            n_mock_asserts=0, n_trivial_asserts=0, n_mocks=0, n_fakes=0,
            n_priv=0, n_priv_imports=0, n_dunder_new=0, has_src_inspect=False,
            has_real_db=False, has_real_net=False, has_real_subproc=False,
            has_issue_ref=False, has_cap_only=False, is_os_marked=False,
            is_low_topic=False, prod_modules=(), imported_test_paths=(),
            syntax_error=True,
        )

    func_signals: list[FunctionSignal] = []
    n_asserts = 0
    n_mock_asserts = 0
    n_trivial_asserts = 0
    n_mocks = 0
    n_fakes = 0
    n_priv = 0
    n_dunder_new = 0

    for node in ast.walk(tree):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name.startswith("test_"):
            func_signals.append(_analyze_function(node))
        elif isinstance(node, ast.ClassDef) and _FAKE_CLASS_RE.match(node.name):
            n_fakes += 1
        elif isinstance(node, ast.Assert):
            n_asserts += 1
            if _is_trivial_assert(node):
                n_trivial_asserts += 1
        elif isinstance(node, ast.Attribute):
            if node.attr == "__new__":
                n_dunder_new += 1
            elif node.attr.startswith("_") and not node.attr.startswith("__"):
                n_priv += 1
        elif isinstance(node, ast.Call):
            if _is_mock_or_patch_call(node):
                n_mocks += 1
            if isinstance(node.func, ast.Attribute):
                if node.func.attr in ("raises", "warns"):
                    n_asserts += 1
                elif node.func.attr.startswith(_MOCK_ASSERT_PREFIXES):
                    n_mock_asserts += 1
                    n_asserts += 1

    prod_mods, imported_tests, priv_imports = _extract_imports(tree, rel, text)
    has_src_inspect = _module_uses_repo_source_read(tree)
    has_real_db = bool(_REAL_DB_RE.search(text))
    has_real_net = bool(_REAL_NET_RE.search(text))
    helper_spawns, has_helper_subject = _coverage_blind_helpers(tree, rel, repo_root)
    has_real_subproc = bool(_REAL_SUBPROC_RE.search(text)) or helper_spawns
    has_cap_only = bool(_CAP_FIXTURE_RE.search(text)) and not (
        has_real_db or has_real_net or has_real_subproc
    )
    header = text[:800]
    has_issue_ref = bool(
        _ISSUE_OR_ROUND_DOC_RE.search(header) or _ISSUE_OR_ROUND_STEM_RE.search(path.stem)
    )

    return FileMetrics(
        rel_path=rel,
        n_lines=n_lines,
        n_tests=len(func_signals),
        n_asserts=n_asserts,
        n_mock_asserts=n_mock_asserts,
        n_trivial_asserts=n_trivial_asserts,
        n_mocks=n_mocks,
        n_fakes=n_fakes,
        n_priv=n_priv,
        n_priv_imports=priv_imports,
        n_dunder_new=n_dunder_new,
        has_src_inspect=has_src_inspect,
        has_real_db=has_real_db,
        has_real_net=has_real_net,
        has_real_subproc=has_real_subproc,
        has_issue_ref=has_issue_ref,
        has_cap_only=has_cap_only,
        is_os_marked="pytest.mark.platforms" in text,
        is_low_topic=bool(_COSMETIC_OR_RETIRED_RE.search(path.stem)),
        prod_modules=tuple(sorted(prod_mods)),
        imported_test_paths=tuple(sorted(imported_tests)),
        functions=tuple(func_signals),
        has_foreign_os_tests=bool(_FOREIGN_OS_MARK_RE.search(text)),
        has_helper_subject=has_helper_subject,
    )


# ── Scoring & classification ─────────────────────────────────────────────────

KEEP_LIST = "scripts/test_value_keep.txt"


def read_keep_list(repo_root: Path) -> set[str]:
    """Tests kept on evidence the static and coverage passes cannot see (e.g. a mutation run)."""
    path = repo_root / KEEP_LIST
    if not path.is_file():
        return set()
    return {
        line.split("#", 1)[0].strip() for line in path.read_text(encoding="utf-8-sig").splitlines()
        if line.split("#", 1)[0].strip()
    }


def _hard_protection_reason(
    m: FileMetrics, ci_refs: set[str], repo_refs: dict[str, set[str]] | None = None,
    keep: set[str] | None = None,
) -> str | None:
    if keep and m.rel_path in keep:
        return "evidence_keep"
    if m.rel_path in ci_refs:
        return "ci_referenced"
    if m.rel_path.startswith(_PROTECTED_DIR_PREFIXES):
        return "e2e_contract_or_ci_suite"
    if _SECURITY_PATH_RE.search(m.rel_path):
        return "security_boundary"
    if repo_refs and repo_refs.get(m.rel_path):
        return "repo_referenced"
    # Coverage-blind kinds: in-process coverage cannot see what these check, so neither the
    # coverage gate nor a mutation run can show they are redundant. Keep them.
    if m.has_src_inspect:
        return "repo_artifact_guard"
    if m.has_real_subproc:
        return "subprocess_driven"
    if m.has_foreign_os_tests:
        return "foreign_os_only"
    if m.has_helper_subject:
        return "test_helper_subject"
    nt = max(m.n_tests, 1)
    mocks_per_test = m.n_mocks / nt
    priv_per_test = m.n_priv / nt
    if (
        m.n_tests >= 10
        and mocks_per_test < 1.5
        and priv_per_test < 2.5
        and m.n_dunder_new == 0
        and not m.has_src_inspect
        and not m.is_low_topic
    ):
        return "comprehensive_behavioral_suite"
    if (
        m.n_tests >= 20
        and not m.has_src_inspect
        and not m.is_low_topic
        and "left_core" not in m.rel_path
        and "shared_metrics" not in m.rel_path
    ):
        return "large_canonical_suite"
    return None


def classify_primary_category(reasons: list[str]) -> str:
    priority = (
        ("zero_tests", "dead_or_empty"),
        ("syntax_error", "dead_or_empty"),
        ("source_text_inspection", "source_text_inspection"),
        ("constructor_bypass", "whitebox_constructor_bypass"),
        ("mock_echo_assertions", "mock_dominated"),
        ("trivial_assertions_only", "trivial_or_cosmetic"),
        ("cosmetic_telemetry_or_retired_topic", "trivial_or_cosmetic"),
        ("heavy_mocking", "mock_dominated"),
        ("heavy_private_coupling", "whitebox_private_coupling"),
        ("micro_fragmented_file", "micro_fragmented_regression"),
        ("single_issue_or_review_round", "micro_fragmented_regression"),
        ("log_or_stdout_only", "trivial_or_cosmetic"),
        ("moderate_mocking", "mock_dominated"),
        ("private_coupling", "whitebox_private_coupling"),
        ("redundant_target_cluster", "redundant_module_overlap"),
    )
    reason_set = set(reasons)
    for key, category in priority:
        if key in reason_set:
            return category
    return "low_signal_other"


def _low_value_points(m: FileMetrics, max_siblings: int) -> tuple[int, list[str]]:
    score = 0
    reasons: list[str] = []
    nt = max(m.n_tests, 1)
    mocks_per_test = m.n_mocks / nt
    priv_per_test = m.n_priv / nt

    if m.n_tests == 0:
        score += 10
        reasons.append("zero_tests")
    if m.has_src_inspect and not (m.has_real_db or m.has_real_net or m.has_real_subproc):
        score += 6
        reasons.append("source_text_inspection")
    if m.n_dunder_new >= 1:
        score += 4
        reasons.append("constructor_bypass")
    if mocks_per_test >= 2.5 or (m.n_tests <= 4 and mocks_per_test >= 1.5):
        score += 3
        reasons.append("heavy_mocking")
    elif mocks_per_test >= 1.2:
        score += 2
        reasons.append("moderate_mocking")
    if m.n_mock_asserts > 0 and m.n_mock_asserts * 2 >= max(m.n_asserts, 1):
        score += 3
        reasons.append("mock_echo_assertions")
    if m.n_fakes >= 2 and m.n_tests <= 8:
        score += 2
        reasons.append("fake_scaffolding")
    elif m.n_fakes == 1 and m.n_tests <= 4:
        score += 1
        reasons.append("fake_scaffolding")
    if priv_per_test >= 3.0 or (m.n_priv_imports >= 2 and m.n_tests <= 4):
        score += 3
        reasons.append("heavy_private_coupling")
    elif priv_per_test >= 1.5 or m.n_priv_imports >= 1:
        score += 2
        reasons.append("private_coupling")
    if m.n_tests <= 2:
        score += 3
        reasons.append("micro_fragmented_file")
    elif m.n_tests <= 4:
        score += 2
        reasons.append("small_fragmented_file")
    elif m.n_tests <= 6:
        score += 1
        reasons.append("narrow_file")
    if m.has_issue_ref and m.n_tests <= 8:
        score += 2
        reasons.append("single_issue_or_review_round")
    if m.is_low_topic:
        score += 3
        reasons.append("cosmetic_telemetry_or_retired_topic")
    if m.has_cap_only:
        score += 2
        reasons.append("log_or_stdout_only")
    if m.n_asserts > 0 and (m.n_trivial_asserts / m.n_asserts) >= 0.6:
        score += 4
        reasons.append("trivial_assertions_only")
    if max_siblings >= 20:
        score += 2
        reasons.append("redundant_target_cluster")
    elif max_siblings >= 8:
        score += 1
        reasons.append("overlapping_target_cluster")
    return score, reasons


def _behavioral_value_credits(m: FileMetrics) -> tuple[int, list[str]]:
    credit = 0
    reasons: list[str] = []
    nt = max(m.n_tests, 1)
    mocks_per_test = m.n_mocks / nt

    if m.has_real_db:
        credit += 2
        reasons.append("credit:real_sqlite")
    if m.has_real_net:
        credit += 2
        reasons.append("credit:real_http_or_socket")
    if m.has_real_subproc:
        credit += 2
        reasons.append("credit:real_subprocess")
    if m.n_tests >= 7 and mocks_per_test < 1.0 and m.n_dunder_new == 0:
        credit += 2
        reasons.append("credit:solid_unit_suite")
    if m.is_os_marked and (m.has_real_subproc or m.has_real_db or m.has_real_net):
        credit += 2
        reasons.append("credit:os_native_io")
    return credit, reasons


def score_file(
    metrics: FileMetrics, max_siblings: int, ci_refs: set[str],
    repo_refs: dict[str, set[str]] | None = None, keep: set[str] | None = None,
) -> tuple[int, list[str], str | None]:
    """Return ``(score, reasons, protection_reason)`` for a single test file."""
    if metrics.syntax_error:
        return 100, ["syntax_error"], None
    protection = _hard_protection_reason(metrics, ci_refs, repo_refs, keep)
    if protection is not None:
        return -100, [f"protected:{protection}"], protection
    raw_score, low_reasons = _low_value_points(metrics, max_siblings)
    credit, credit_reasons = _behavioral_value_credits(metrics)
    return raw_score - credit, low_reasons + credit_reasons, None


# ── Repository-wide audit ────────────────────────────────────────────────────

def _apply_module_coverage_floor(
    audits_by_rel: dict[str, FileAudit],
    module_to_files: dict[str, list[str]],
) -> None:
    """Retain at least the best behavioral test file for each tested production module."""
    zero_val_reasons = {"zero_tests", "syntax_error", "source_text_inspection"}
    for files in module_to_files.values():
        if not files or any(audits_by_rel[f].decision == "keep" for f in files):
            continue
        best_rel = min(
            files,
            key=lambda f: (
                audits_by_rel[f].score,
                -audits_by_rel[f].metrics.n_tests,
                f,
            ),
        )
        best = audits_by_rel[best_rel]
        if set(best.reasons) & zero_val_reasons or "left_core" in best_rel:
            continue
        best.decision = "keep"
        best.protection_reason = "module_coverage_floor"
        best.reasons.append("protected:module_coverage_floor")


def _apply_transitive_import_closure(
    audits_by_rel: dict[str, FileAudit],
    imported_by: dict[str, set[str]],
) -> None:
    """Promote any pruned test file imported/referenced by a kept test file to keep."""
    changed = True
    while changed:
        changed = False
        kept = {rel for rel, audit in audits_by_rel.items() if audit.decision == "keep"}
        for rel, audit in audits_by_rel.items():
            if audit.decision != "prune":
                continue
            if imported_by.get(rel, set()) & kept:
                audit.decision = "keep"
                audit.protection_reason = "transitive_test_import"
                audit.reasons.append("protected:transitive_test_import")
                changed = True


def _build_summary(
    audits: list[FileAudit],
    module_to_files: dict[str, list[str]],
    threshold: int,
) -> AuditSummary:
    kept = [a for a in audits if a.decision == "keep"]
    pruned = [a for a in audits if a.decision == "prune"]
    total_files = len(audits)
    total_tests = sum(a.metrics.n_tests for a in audits)
    kept_tests = sum(a.metrics.n_tests for a in kept)
    pruned_tests = total_tests - kept_tests
    total_loc = sum(a.metrics.n_lines for a in audits)
    kept_loc = sum(a.metrics.n_lines for a in kept)
    pruned_loc = total_loc - kept_loc

    kept_set = {a.metrics.rel_path for a in kept}
    covered_after = sum(
        1 for files in module_to_files.values() if any(f in kept_set for f in files)
    )
    total_mods = len(module_to_files)

    cat_counts: dict[str, int] = dict(
        collections.Counter(a.primary_category for a in pruned).most_common()
    )
    prot_counts: dict[str, int] = dict(
        collections.Counter(
            a.protection_reason for a in kept if a.protection_reason is not None
        ).most_common()
    )

    dir_map: dict[str, dict[str, int]] = {}
    for audit in audits:
        parts = Path(audit.metrics.rel_path).parts
        top_dir = parts[1] if len(parts) > 2 else "<root>"
        entry = dir_map.setdefault(
            top_dir, {"total": 0, "kept": 0, "pruned": 0, "pruned_loc": 0}
        )
        entry["total"] += 1
        if audit.decision == "prune":
            entry["pruned"] += 1
            entry["pruned_loc"] += audit.metrics.n_lines
        else:
            entry["kept"] += 1
    dir_breakdown = dict(
        sorted(dir_map.items(), key=lambda kv: (-kv[1]["pruned"], kv[0]))
    )

    return AuditSummary(
        threshold=threshold,
        total_files=total_files,
        kept_files=len(kept),
        pruned_files=len(pruned),
        pruned_file_pct=round(100.0 * len(pruned) / max(total_files, 1), 2),
        total_tests=total_tests,
        kept_tests=kept_tests,
        pruned_tests=pruned_tests,
        pruned_test_pct=round(100.0 * pruned_tests / max(total_tests, 1), 2),
        total_loc=total_loc,
        kept_loc=kept_loc,
        pruned_loc=pruned_loc,
        pruned_loc_pct=round(100.0 * pruned_loc / max(total_loc, 1), 2),
        prod_modules_total=total_mods,
        prod_modules_covered_after=covered_after,
        prod_module_coverage_pct=round(100.0 * covered_after / max(total_mods, 1), 2),
        kept_os_marked_files=sum(1 for a in kept if a.metrics.is_os_marked),
        category_counts=cat_counts,
        protection_counts=prot_counts,
        directory_breakdown=dir_breakdown,
    )


def _apply_coverage_gate(audits_by_rel: dict[str, FileAudit], coverage_dir: Path) -> None:
    """Keep every candidate whose production arcs the rest of the suite would not execute."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import test_value_coverage as tvc

    evidence = tvc.load(coverage_dir)
    candidates = {rel for rel, a in audits_by_rel.items() if a.decision == "prune"}
    result = tvc.gate(candidates, evidence)
    for rel in result.unmeasured:
        _keep(audits_by_rel[rel], "coverage_unmeasured")
    for rel, gain in result.restore:
        _keep(audits_by_rel[rel], "coverage_unique")
        audits_by_rel[rel].reasons.append(f"coverage:unique_arcs={gain}")


def _keep(audit: FileAudit, why: str) -> None:
    audit.decision = "keep"
    audit.protection_reason = why
    audit.reasons.append(f"protected:{why}")


def audit_repository(
    repo_root: Path,
    *,
    threshold: int = 4,
    enforce_module_floor: bool = True,
    tests_dir: str = "tests",
    coverage_dir: Path | None = None,
) -> tuple[list[FileAudit], AuditSummary]:
    """Audit all ``test_*.py`` files under ``tests_dir`` and return decisions + summary.

    With ``coverage_dir`` (``scripts/test_value_coverage.py collect`` output) a static
    candidate is only pruned when the rest of the suite executes every production arc it does.
    """
    root = repo_root.resolve()
    ci_refs = collect_ci_referenced_tests(root)
    test_root = root / tests_dir
    test_paths = sorted(test_root.rglob("test_*.py")) if test_root.exists() else []

    metrics_list = [analyze_test_file(p, root) for p in test_paths]
    repo_refs = collect_repo_referenced_tests(root, {m.rel_path for m in metrics_list})
    keep = read_keep_list(root)
    module_to_files: dict[str, list[str]] = collections.defaultdict(list)
    imported_by: dict[str, set[str]] = collections.defaultdict(set)

    for m in metrics_list:
        for mod in m.prod_modules:
            module_to_files[mod].append(m.rel_path)
        for dep in m.imported_test_paths:
            imported_by[dep].add(m.rel_path)

    audits: list[FileAudit] = []
    audits_by_rel: dict[str, FileAudit] = {}
    for m in metrics_list:
        max_sib = max((len(module_to_files[mod]) for mod in m.prod_modules), default=0)
        score, reasons, protection = score_file(m, max_sib, ci_refs, repo_refs, keep)
        decision = "prune" if (protection is None and score >= threshold) else "keep"
        audit = FileAudit(
            metrics=m,
            max_module_siblings=max_sib,
            score=score,
            primary_category=classify_primary_category(reasons) if decision == "prune" else "kept",
            reasons=reasons,
            decision=decision,
            protection_reason=protection,
        )
        audits.append(audit)
        audits_by_rel[m.rel_path] = audit

    if enforce_module_floor:
        _apply_module_coverage_floor(audits_by_rel, module_to_files)
    _apply_transitive_import_closure(audits_by_rel, imported_by)
    if coverage_dir is not None:
        _apply_coverage_gate(audits_by_rel, coverage_dir)
        _apply_transitive_import_closure(audits_by_rel, imported_by)

    for audit in audits:
        if audit.decision == "keep":
            audit.primary_category = "kept"

    summary = _build_summary(audits, module_to_files, threshold)
    return audits, summary


# ── Reporting & pruning ──────────────────────────────────────────────────────

def render_markdown_report(audits: list[FileAudit], summary: AuditSummary) -> str:
    """Render an auditable markdown summary of the low-value test analysis."""
    lines = [
        "# Low-Value Test Audit Report",
        "",
        f"- **Prune score threshold:** `>= {summary.threshold}`",
        f"- **Test files:** {summary.total_files:,} total → **{summary.kept_files:,} kept**, "
        f"**{summary.pruned_files:,} pruned ({summary.pruned_file_pct:.1f}%)**",
        f"- **Test functions (`def test_*`):** {summary.total_tests:,} total → "
        f"**{summary.kept_tests:,} kept**, **{summary.pruned_tests:,} pruned ({summary.pruned_test_pct:.1f}%)**",
        f"- **Test LOC:** {summary.total_loc:,} total → **{summary.kept_loc:,} kept**, "
        f"**{summary.pruned_loc:,} pruned ({summary.pruned_loc_pct:.1f}%)**",
        f"- **Production module coverage retained:** "
        f"**{summary.prod_modules_covered_after:,} / {summary.prod_modules_total:,} "
        f"({summary.prod_module_coverage_pct:.1f}%)**",
        f"- **OS-marked (`pytest.mark.platforms`) files retained:** {summary.kept_os_marked_files:,}",
        "",
        "## Pruned Files by Primary Low-Value Category",
        "",
        "| Category | Pruned Files |",
        "|---|---:|",
    ]
    for cat, count in summary.category_counts.items():
        lines.append(f"| `{cat}` | {count:,} |")

    lines.extend([
        "",
        "## Protected / Retained Files by Guardrail",
        "",
        "| Protection Rule | Retained Files |",
        "|---|---:|",
    ])
    for rule, count in summary.protection_counts.items():
        lines.append(f"| `{rule}` | {count:,} |")

    lines.extend([
        "",
        "## Directory Breakdown (Top 25)",
        "",
        "| Directory | Total | Kept | Pruned | Pruned % | Pruned LOC |",
        "|---|---:|---:|---:|---:|---:|",
    ])
    for name, info in list(summary.directory_breakdown.items())[:25]:
        pct = 100.0 * info["pruned"] / max(info["total"], 1)
        lines.append(
            f"| `tests/{name}` | {info['total']:,} | {info['kept']:,} | "
            f"{info['pruned']:,} | {pct:.1f}% | {info['pruned_loc']:,} |"
        )

    top_pruned = sorted(
        (a for a in audits if a.decision == "prune"),
        key=lambda a: (-a.score, -a.metrics.n_lines, a.metrics.rel_path),
    )[:40]
    lines.extend([
        "",
        "## Highest-Score Prune Candidates (Top 40)",
        "",
        "| Score | Category | Tests | LOC | Path | Reasons |",
        "|---:|---|---:|---:|---|---|",
    ])
    for a in top_pruned:
        reasons_str = ", ".join(a.reasons[:6])
        lines.append(
            f"| {a.score} | `{a.primary_category}` | {a.metrics.n_tests} | "
            f"{a.metrics.n_lines} | `{a.metrics.rel_path}` | {reasons_str} |"
        )
    return "\n".join(lines) + "\n"


MANIFEST = "pm/pantheon-pruned-tests.txt"
_MANIFEST_HEADER = """\
# Test files Pantheon deleted as low-value (scripts/test_value_audit.py).
# Upstream intake (hermes_cli/upstream/intake.py) resolves upstream edits to these paths in
# favor of the deletion, so they neither conflict nor come back. Remove a line to restore
# a test on purpose (git show <commit>^:<path> > <path>).
"""


def read_manifest(repo_root: Path) -> set[str]:
    path = repo_root / MANIFEST
    if not path.is_file():
        return set()
    return {
        line for raw in path.read_text(encoding="utf-8-sig").splitlines()
        if (line := raw.strip()) and not line.startswith("#")
    }


def write_manifest(repo_root: Path, paths: set[str]) -> None:
    """Record pruned paths. A listed path that exists again (restored by hand) drops out."""
    keep = sorted(p for p in paths if not (repo_root / p).exists())
    path = repo_root / MANIFEST
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(_MANIFEST_HEADER + "".join(f"{p}\n" for p in keep), encoding="utf-8")


def prune_files(repo_root: Path, audits: list[FileAudit], *, apply: bool = False) -> list[str]:
    """Delete files marked ``prune`` when ``apply=True`` and record them in the manifest."""
    targets = [a.metrics.rel_path for a in audits if a.decision == "prune"]
    if not apply:
        return targets
    for rel in targets:
        full = repo_root / rel
        if full.exists():
            full.unlink()
    write_manifest(repo_root, read_manifest(repo_root) | set(targets))
    return targets


def _serialize_audit(audits: list[FileAudit], summary: AuditSummary) -> dict[str, object]:
    return {
        "summary": asdict(summary),
        "files": [
            {
                "path": a.metrics.rel_path,
                "decision": a.decision,
                "score": a.score,
                "primary_category": a.primary_category,
                "protection_reason": a.protection_reason,
                "reasons": a.reasons,
                "n_lines": a.metrics.n_lines,
                "n_tests": a.metrics.n_tests,
                "n_mocks": a.metrics.n_mocks,
                "n_priv": a.metrics.n_priv,
                "n_dunder_new": a.metrics.n_dunder_new,
                "max_module_siblings": a.max_module_siblings,
                "low_value_functions": [
                    f.name for f in a.metrics.functions if f.low_value_reasons
                ],
            }
            for a in audits
        ],
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="test_value_audit",
        description="Identify and optionally prune low-value Python test files.",
    )
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="Repository root directory (default: parent of scripts/).",
    )
    parser.add_argument(
        "--threshold",
        type=int,
        default=4,
        help="Minimum low-value score to mark a non-protected test file for pruning (default: 4).",
    )
    parser.add_argument(
        "--no-module-floor",
        action="store_true",
        help="Disable per-module coverage retention floor.",
    )
    parser.add_argument("--summary", action="store_true", help="Print human-readable summary to stdout.")
    parser.add_argument("--json", type=Path, dest="json_out", help="Write full audit JSON report to path.")
    parser.add_argument("--markdown", type=Path, dest="md_out", help="Write markdown audit report to path.")
    parser.add_argument("--prune", action="store_true", help="Report files to prune (dry-run unless --apply).")
    parser.add_argument("--apply", action="store_true", help="Actually delete files when used with --prune.")
    parser.add_argument(
        "--coverage-dir", type=Path,
        help="Output of `scripts/test_value_coverage.py collect`; required for --apply.",
    )
    parser.add_argument(
        "--static-only", action="store_true",
        help="Allow --apply without coverage evidence (not recommended: static scores alone "
        "flagged many tests that are the only check of their behaviour).",
    )
    parser.add_argument(
        "--paths", nargs="+",
        help="Only report these test files (e.g. tests that arrived from upstream).",
    )
    args = parser.parse_args(argv)
    if args.apply and args.coverage_dir is None and not args.static_only:
        parser.error("--apply needs --coverage-dir (or --static-only)")

    audits, summary = audit_repository(
        args.repo_root,
        threshold=args.threshold,
        enforce_module_floor=not args.no_module_floor,
        coverage_dir=args.coverage_dir,
    )
    if args.paths:
        wanted = {Path(p).as_posix() for p in args.paths}
        for audit in audits:
            if audit.metrics.rel_path in wanted:
                print(f"{audit.decision}\t{audit.score}\t{audit.metrics.rel_path}\t"
                      f"{audit.protection_reason or audit.primary_category}")
        return 0

    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(
            json.dumps(_serialize_audit(audits, summary), indent=2) + "\n",
            encoding="utf-8",
        )
    if args.md_out:
        args.md_out.parent.mkdir(parents=True, exist_ok=True)
        args.md_out.write_text(render_markdown_report(audits, summary), encoding="utf-8")
    if args.summary or (not args.json_out and not args.md_out and not args.prune):
        print(render_markdown_report(audits, summary))
    if args.prune:
        targets = prune_files(args.repo_root, audits, apply=args.apply)
        verb = "Deleted" if args.apply else "Would delete (dry-run; pass --apply to delete)"
        print(f"{verb} {len(targets):,} low-value test files.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
