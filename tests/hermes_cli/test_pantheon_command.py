"""``pantheon`` is the command, ``hermes`` its alias, and neither touches a release-pinned service."""

from __future__ import annotations

import os
import subprocess
import tomllib
from pathlib import Path

import pytest

from hermes_cli import _launchers, gateway_service_owner

REPO = Path(__file__).resolve().parents[2]
SHIM = REPO / "scripts" / "fork-runtime" / "pantheon"


def test_both_names_start_the_same_entry_point():
    scripts = tomllib.loads((REPO / "pyproject.toml").read_text(encoding="utf-8"))["project"]["scripts"]
    assert scripts["pantheon"] == scripts["hermes"]
    assert _launchers.ENTRY_POINTS["pantheon"] == _launchers.ENTRY_POINTS["hermes"]
    assert {"pantheon", "hermes"} <= set(_launchers.WINDOWS_BIN_LAUNCHERS)


@pytest.mark.skipif(os.name == "nt", reason="POSIX launchers")
def test_update_adds_pantheon_beside_our_hermes_only(tmp_path):
    root, ours, foreign = tmp_path / "root", tmp_path / "ours", tmp_path / "foreign"
    for directory in (ours, foreign):
        directory.mkdir()
    (ours / "hermes").write_text(f'#!/bin/sh\nexec {root}/.hermes/bin/hermes "$@"\n')
    (foreign / "hermes").write_text('#!/bin/sh\nexec /opt/other/hermes "$@"\n')
    for directory in (ours, foreign):
        _launchers._publish_conveniences(root, directory, ("pantheon", "hermes"), create=False)
    assert str(root / ".hermes/bin/pantheon") in (ours / "pantheon").read_text()
    assert not (foreign / "pantheon").exists()


def test_a_stored_release_never_publishes_itself_as_the_command(tmp_path, monkeypatch):
    monkeypatch.setattr(Path, "home", lambda: tmp_path / "home")
    root = tmp_path / "hermes-fork-runtime" / "releases" / ("a" * 40) / "source"
    root.mkdir(parents=True)
    assert _launchers.expose_cli(root) == {"ok": True, "skipped": "release-store"}
    assert not (tmp_path / "home").exists()


@pytest.mark.parametrize("name", ["pantheon", "hermes"])
def test_lifecycle_guards_refuse_both_names(name):
    from approval.detection.patterns import detect_dangerous_command
    from cron.lifecycle_guard import contains_gateway_lifecycle_command

    for command in (f"{name} gateway restart", f"{name} -p work gateway stop"):
        assert detect_dangerous_command(command)[0], command
    assert contains_gateway_lifecycle_command(f"{name} gateway restart")
    assert contains_gateway_lifecycle_command(f"{name} -p default gateway restart")
    assert detect_dangerous_command(f"{name} update")[0]
    assert detect_dangerous_command(f"{name} config set approvals.mode off")[0]


def test_a_release_pinned_unit_is_never_rewritten(tmp_path):
    unit = tmp_path / "hermes-gateway.service"
    unit.write_text("[Service]\nExecStart=/legacy/bin/hermes gateway run\n")
    pin = tmp_path / "hermes-gateway.service.d" / "90-hermes-fork-runtime.conf"
    pin.parent.mkdir()
    pin.write_text("[Service]\n")
    assert not gateway_service_owner.unit_belongs_to_caller(unit, False, "rewrite")


@pytest.mark.skipif(os.name == "nt", reason="bash shim")
def test_shim_follows_the_pinned_release(tmp_path):
    runtime, config = tmp_path / "runtime", tmp_path / "config"
    old, new = "a" * 40, "b" * 40
    for sha in (old, new):
        python = runtime / "releases" / sha / "venv" / "bin" / "python"
        python.parent.mkdir(parents=True)
        python.write_text(f'#!/bin/sh\necho {sha} "$@"\n')
        python.chmod(0o755)
    (runtime / "active").write_text(old)
    pin = config / "systemd/user/hermes-gateway.service.d/90-hermes-fork-runtime.conf"
    pin.parent.mkdir(parents=True)
    alias = tmp_path / "hermes"
    alias.symlink_to(SHIM)
    env = {**os.environ, "PANTHEON_RUNTIME_ROOT": str(runtime), "XDG_CONFIG_HOME": str(config)}

    def run(command):
        return subprocess.run([str(command), "status"], env=env, capture_output=True, text=True, timeout=20,
                              check=False)

    assert run(SHIM).stdout.split()[0] == old  # no pin yet: the recorded release
    pin.write_text(f'[Service]\nExecStart=\nExecStart="{runtime}/releases/{new}/venv/bin/python" "-m" "x"\n')
    before = pin.read_text()
    assert run(SHIM).stdout == run(alias).stdout == f"{new} -I -m hermes_cli.main status\n"
    assert pin.read_text() == before
    pin.write_text(before.replace(new, "c" * 40))
    assert run(SHIM).returncode == 127  # a missing release fails; it never runs another one
