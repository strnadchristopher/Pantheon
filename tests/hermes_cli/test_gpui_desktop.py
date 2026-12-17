"""``hermes desktop`` launches the installed Pantheon GPUI client; it never builds anything."""

import argparse
import stat
import subprocess
import sys
import time
from pathlib import Path

import pytest

from hermes_cli import gpui_desktop
from hermes_cli.subcommands.gui import build_gui_parser


def _parse(argv):
    parser = argparse.ArgumentParser()
    build_gui_parser(parser.add_subparsers(), cmd_gui=gpui_desktop.cmd_gui)
    return parser.parse_args(argv)


def _install(root: Path, name: str = "hermes-desktop-gpui") -> Path:
    release = root / "releases" / "20261211.0715-08997eec179b"
    release.mkdir(parents=True)
    exe = release / name
    exe.write_text("#!/bin/sh\n", encoding="utf-8")
    exe.chmod(exe.stat().st_mode | stat.S_IXUSR)
    (root / "current").symlink_to(release, target_is_directory=True)
    return root / "current" / name


def test_install_root_follows_the_installers_layout(tmp_path):
    assert gpui_desktop.install_root({"PANTHEON_GPUI_ROOT": str(tmp_path)}, "linux") == tmp_path
    assert gpui_desktop.install_root({"XDG_DATA_HOME": str(tmp_path)}, "linux") == tmp_path / "pantheon-gpui"
    assert gpui_desktop.install_root({}, "linux") == Path.home() / ".local/share/pantheon-gpui"
    assert gpui_desktop.install_root({"LOCALAPPDATA": str(tmp_path)}, "win32") == tmp_path / "Pantheon" / "gpui"
    assert gpui_desktop.install_root({}, "darwin") is None


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX symlinked install layout")
def test_installed_executable_requires_an_executable_current_release(tmp_path):
    env = {"PANTHEON_GPUI_ROOT": str(tmp_path)}
    assert gpui_desktop.installed_executable(env, "linux") is None
    exe = _install(tmp_path)
    assert gpui_desktop.installed_executable(env, "linux") == exe
    exe.resolve().chmod(0o644)
    assert gpui_desktop.installed_executable(env, "linux") is None


def test_windows_install_before_the_rename_is_still_found(tmp_path):
    env = {"LOCALAPPDATA": str(tmp_path)}
    legacy = tmp_path / "Hermes-Fork" / "gpui" / "current"
    legacy.mkdir(parents=True)
    (legacy / "hermes-desktop-gpui.exe").write_text("x", encoding="utf-8")
    assert gpui_desktop.installed_executable(env, "win32") == legacy / "hermes-desktop-gpui.exe"
    current = tmp_path / "Pantheon" / "gpui" / "current"
    current.mkdir(parents=True)
    (current / "hermes-desktop-gpui.exe").write_text("x", encoding="utf-8")
    assert gpui_desktop.installed_executable(env, "win32") == current / "hermes-desktop-gpui.exe"


def test_parser_has_no_build_options_and_forwards_client_arguments():
    args = _parse(["desktop", "--", "--python", "/opt/python"])
    assert args.client_args == ["--", "--python", "/opt/python"]
    assert not args.print_path
    assert _parse(["gui", "--print-path"]).print_path
    for retired in ("--build-only", "--skip-build", "--source", "--force-build"):
        with pytest.raises(SystemExit):
            _parse(["desktop", retired])


def test_missing_client_prints_the_install_command(monkeypatch, tmp_path, capsys):
    monkeypatch.setattr(sys, "platform", "linux")
    monkeypatch.setenv("PANTHEON_GPUI_ROOT", str(tmp_path / "absent"))
    monkeypatch.setattr(subprocess, "Popen", lambda *a, **k: pytest.fail("nothing to launch"))
    assert gpui_desktop.cmd_gui(_parse(["desktop"])) == 1
    err = capsys.readouterr().err
    assert "not installed" in err and gpui_desktop.INSTALL_SH in err


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX symlinked install layout")
def test_launches_the_installed_client_detached_with_forwarded_arguments(monkeypatch, tmp_path, capsys):
    monkeypatch.setattr(sys, "platform", "linux")
    monkeypatch.setenv("PANTHEON_GPUI_ROOT", str(tmp_path))
    exe = _install(tmp_path)
    launched = []
    monkeypatch.setattr(subprocess, "Popen", lambda command, **options: launched.append((command, options)))
    assert gpui_desktop.cmd_gui(_parse(["desktop", "--", "--python", "/opt/python"])) == 0
    [(command, options)] = launched
    assert command == [str(exe), "--python", "/opt/python"]
    assert options["start_new_session"] is True
    assert options["stdin"] == options["stdout"] == options["stderr"] == subprocess.DEVNULL
    assert str(exe) in capsys.readouterr().out


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX symlinked install layout")
def test_print_path_prints_without_launching(monkeypatch, tmp_path, capsys):
    monkeypatch.setattr(sys, "platform", "linux")
    monkeypatch.setenv("PANTHEON_GPUI_ROOT", str(tmp_path))
    exe = _install(tmp_path)
    monkeypatch.setattr(subprocess, "Popen", lambda *a, **k: pytest.fail("must not launch"))
    assert gpui_desktop.cmd_gui(_parse(["desktop", "--print-path"])) == 0
    assert capsys.readouterr().out.strip() == str(exe)


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX exec")
def test_a_real_launch_starts_the_installed_binary(monkeypatch, tmp_path):
    monkeypatch.setattr(sys, "platform", "linux")
    root = tmp_path / "root"
    monkeypatch.setenv("PANTHEON_GPUI_ROOT", str(root))
    exe = _install(root)
    marker = tmp_path / "started"
    exe.resolve().write_text(f"#!/bin/sh\nprintf '%s' \"$*\" > {marker}\n", encoding="utf-8")
    assert gpui_desktop.cmd_gui(_parse(["desktop", "--", "a", "b"])) == 0
    deadline = time.monotonic() + 10
    while not marker.exists() and time.monotonic() < deadline:
        time.sleep(0.05)
    assert marker.read_text() == "a b"
