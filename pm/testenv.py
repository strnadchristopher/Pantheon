"""The isolated environment a checkout's test suite runs under.

Activation builds it beside the checkout's install state, and CI builds it the
same way. It carries the locked project dependencies plus the ``dev`` and
``test`` groups. It is a side environment
(``ensure_project_environment``), never the selected application generation:
test-only dependencies must not enter PM facts or anything that ships.
"""
from __future__ import annotations

import json
import os
import subprocess
from collections.abc import Mapping, Sequence
from pathlib import Path

from pm.environments import install_state_dir, installs_root

NAME = "test-environment"
# The default developer environment includes the app's normal features.
# CI lanes pass their wider provider matrix explicitly.
DEFAULT_TEST_EXTRAS = ("all",)
GROUPS = ("dev", "test")
# Optional pm packages a checkout's developers run; user installs never request them.
DEVELOPER_TOOLS = ("just",)


def developer_tools(pinned: Sequence[str]) -> list[str]:
    """The developer tools this lockfile pins; an older lockfile without one still installs."""
    return [name for name in DEVELOPER_TOOLS if name in pinned]


def testenv_root(project_root: Path) -> Path:
    return install_state_dir(project_root) / NAME


def ensure_testenv(
    project_root: Path, extras: Sequence[str] | None = None, *, env: Mapping[str, str] | None = None,
) -> Path:
    """Build the test environment unless its locked inputs are unchanged; return its python."""
    from pm import ensure_project_environment

    chosen = sorted(set(DEFAULT_TEST_EXTRAS if extras is None else extras))
    return ensure_project_environment(NAME, project_root, extras=chosen, groups=GROUPS,
                                      root=testenv_root(project_root), env=env, explicit=True)


def testenv_python(project_root: Path) -> Path | None:
    """The selected test interpreter, read without acquiring tools or writing state."""
    from pm.operations import environment_python

    return environment_python(NAME, root=testenv_root(project_root))


def _runs(python: Path) -> bool:
    env = {key: value for key, value in os.environ.items() if key not in ("PYTHONPATH", "PYTHONHOME", "VIRTUAL_ENV")}
    try:
        return subprocess.run([str(python), "-c", "pass"], env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=30, check=False).returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


def borrowed_hook_python(project_root: Path, installs: Path | None = None) -> Path | None:
    """Which interpreter a git hook runs under when its checkout's own install is not current.

    A hook needs a project-free environment with the checkout first on ``PYTHONPATH``, not this
    checkout's application environment (which embeds a snapshot of one worktree's code). The test
    environment is project-free, so any install whose ``active.json`` records the ``inputs``,
    ``extras`` and ``groups`` this checkout would build holds the same environment: return its
    interpreter, or None (build as before) when no install does. The borrower never writes to it,
    leases it or collects it: an install whose checkout is gone is skipped, because that is what
    ``pm.install_states.collect_orphan_install_states`` removes.
    """
    from pm.operations import _selection, environment_python, project_environment_identity

    extras = sorted(set(DEFAULT_TEST_EXTRAS))
    try:
        expected = project_environment_identity(project_root, extras=extras, groups=GROUPS)
        candidates = sorted((installs if installs is not None else installs_root()).glob(f"*/{NAME}/active.json"),
                            key=lambda record: record.stat().st_mtime, reverse=True)
    except (OSError, ValueError, KeyError):
        return None
    if expected is None:
        return None
    for record in candidates:
        state = record.parent.parent
        try:
            if not Path((state / "inputs" / ".project-root").read_text(encoding="utf-8-sig").strip()).exists():
                continue
            selected = _selection(record.parent)
            if (selected.get("inputs") != expected or selected.get("extras") != extras
                    or selected.get("groups") != list(GROUPS)):
                continue
            python = environment_python(NAME, root=record.parent)
        except (OSError, ValueError, json.JSONDecodeError, RuntimeError):
            continue
        except Exception:  # health: allow BLE001 -- a foreign install that cannot be read is not a candidate
            continue
        if python is not None and _runs(python):
            return python
    return None


def parse_extras(value: str) -> list[str] | None:
    """An empty value selects default extras; commas and spaces separate overrides."""
    return value.replace(",", " ").split() or None
