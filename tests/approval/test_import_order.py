"""Every approval module imports first in a fresh interpreter, so a hoisted import cannot hide a cycle."""

import pkgutil
import subprocess
import sys
from pathlib import Path

import pytest

import approval

ROOT = Path(approval.__file__).resolve().parents[1]
MODULES = sorted(m.name for m in pkgutil.walk_packages(approval.__path__, "approval."))


@pytest.mark.parametrize("module", MODULES)
def test_module_imports_first(module, tmp_path):
    proc = subprocess.run([sys.executable, "-c", f"import {module}"], cwd=ROOT, capture_output=True, text=True, check=False,
                          env={"PYTHONPATH": str(ROOT), "HERMES_HOME": str(tmp_path), "PATH": "/usr/bin:/bin"}, timeout=60)
    assert proc.returncode == 0, proc.stderr[-2000:]
