"""Stopped-unit handoff to a verified fork runtime for the two Linux user services."""
from __future__ import annotations

import ast
import json
import os
import re
import subprocess
import sys
import tempfile
from contextlib import contextmanager, suppress
from dataclasses import dataclass
from functools import partial
from pathlib import Path

from hermes_cli._launchers import runtime_command
from hermes_cli._parser import command_argv, scan_profile_flag
from hermes_cli.fork_runtime_release import _atomic_json, _verified, locked
from hermes_platform.host.facts import os_family
from hermes_platform.resolver import locate_command

UNITS = {
    "hermes-gateway.service": ("gateway", "run"),
    "hermes-dashboard.service": ("dashboard",),
}
DROPIN = "90-hermes-fork-runtime.conf"
BUS = "org.freedesktop.systemd1"
INLINE_ROOT = re.compile(r"sys\.path\.insert\(0, (.+?)\); ")
INLINE_HOME = re.compile(r"os\.environ\['HERMES_HOME'\] = os\.environ\.get\('HERMES_HOME'\) or (.+?); ")
_CHANGE_FAILURES = (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError)


class ServiceRestoreError(ValueError):
    """The pre-change service definitions could not be restored and verified."""


@dataclass(frozen=True)
class Unit:
    name: str
    state: str
    pid: int
    control_pid: int
    job: str
    argv: tuple[str, ...]
    flags: tuple[str, ...]


def _user_command(program, *args):
    command = locate_command(program).command
    if not command:
        raise ValueError(f"{program} is unavailable")
    return subprocess.run([*command, "--user", *args], stdin=subprocess.DEVNULL,
                          capture_output=True, text=True, check=True, timeout=15).stdout


def _bus(*args):
    return json.loads(_user_command("busctl", "--json=short", *args))["data"]


def _snapshot(name, *, allow_dirty=False):
    from hermes_cli.gateway_migrate_backends_host import parse_show

    props = parse_show(_user_command(
        "systemctl", "show", "--all", name, "--property=LoadState,ActiveState,MainPID,ControlPID,Job,NeedDaemonReload"
    ))
    if props.get("LoadState") != "loaded" or (not allow_dirty and props.get("NeedDaemonReload") != "no"):
        raise ValueError(f"{name} must be installed and its definition loaded")
    obj = _bus("call", BUS, "/org/freedesktop/systemd1", BUS + ".Manager", "GetUnit", "s", name)[0]
    entries = _bus("get-property", BUS, obj, BUS + ".Service", "ExecStartEx")
    if len(entries) != 1 or not entries[0][1] or entries[0][0] != entries[0][1][0]:
        raise ValueError(f"{name} must have a single direct ExecStart")
    return Unit(name, props["ActiveState"], int(props["MainPID"]), int(props["ControlPID"]),
                props["Job"], tuple(entries[0][1]), tuple(entries[0][2]))


def _stopped(units):
    for unit in units:
        if unit.state not in {"inactive", "failed"} or unit.pid or unit.control_pid or unit.job not in {"", "0"}:
            raise ValueError(f"{unit.name} is active or has a pending job. Arrange a maintenance window first.")


def _launcher_home(executable, script):
    root_match = INLINE_ROOT.search(script)
    home_match = INLINE_HOME.search(script)
    try:
        root = Path(ast.literal_eval(root_match[1])) if root_match else None
        home = Path(ast.literal_eval(home_match[1])) if home_match else None
    except (SyntaxError, TypeError, ValueError):
        raise ValueError("Unsupported inline Hermes launcher") from None
    if not root or not root.is_absolute() or (home is not None and not home.is_absolute()):
        raise ValueError("Unsupported inline Hermes launcher")
    if runtime_command(root, python=executable, home=home)[3] != script:
        raise ValueError("Unsupported inline Hermes launcher")
    return home


def _cli_arguments(unit, original):
    executable, *args = original
    name = Path(executable).name
    home = None
    if name.startswith("python") and args[:2] == ["-m", "hermes_cli.main"]:
        args = args[2:]
    elif name.startswith("python") and args[:3] == ["-I", "-m", "hermes_cli.main"]:
        args = args[3:]
    elif name.startswith("python") and args[:2] == ["-I", "-c"] and len(args) >= 3:
        home, args = _launcher_home(executable, args[2]), args[3:]
    elif name.startswith("python") and args and Path(args[0]).parts[-2:] == ("hermes_cli", "main.py"):
        args = args[1:]
    elif name not in ("pantheon", "hermes"):
        raise ValueError(f"{unit.name} uses an unsupported launcher")
    # systemd expands dollar expressions at execution, after the D-Bus argv is read.
    if unit.flags or any("$" in arg or any(ord(char) < 32 for char in arg) for arg in args):
        raise ValueError(f"{unit.name} uses execution modifiers or dynamic arguments")
    _, count, index = scan_profile_flag(args)
    command = command_argv(args if index is None else args[:index] + args[index + count:])
    verbs = (UNITS[unit.name], ("serve",)) if unit.name == "hermes-dashboard.service" else (UNITS[unit.name],)
    if not any(tuple(command[:len(verb)]) == verb for verb in verbs):
        raise ValueError(f"{unit.name} must start its Hermes service in the foreground")
    return args, home


def _dropin(unit, directory, original):
    from hermes_cli.gateway import _systemd_command

    python = str(directory / "venv/bin/python")
    args, home = _cli_arguments(unit, original)
    setup = []
    if home is not None:
        # The generated source launcher can supply a fallback home. Keep its
        # precedence while loading the candidate modules from the staged venv.
        setup.append(f"os.environ['HERMES_HOME'] = os.environ.get('HERMES_HOME') or {str(home)!r}")
    if unit.name == "hermes-dashboard.service":
        dist = str(directory / "source/hermes_cli/web_dist")
        setup.append(f"os.environ.setdefault('HERMES_WEB_DIST', {dist!r})")
    entry = ["-m", "hermes_cli.main"]
    if setup:
        script = "; ".join(["import os, runpy", *setup,
                            "runpy.run_module('hermes_cli.main', run_name='__main__', alter_sys=True)"])
        entry = ["-c", script]
    argv = [python, "-I", *entry, *args]
    # Preserve the owning environment and profile option. Python isolated mode keeps a
    # previous launcher's PYTHONPATH and working directory from selecting its checkout.
    env = [f"HERMES_PYTHON={python}", f"HERMES_INSTALL_STATE_DIR={directory / 'install-state'}"]
    hooks = ""
    if unit.name == "hermes-gateway.service":
        # The base unit's stop hooks name the checkout that installed it; run this release's instead.
        hooks = "".join(f"\n{key}=\n{key}=-" + _systemd_command([python, "-I", "-m", module])
                        for key, module in (("ExecStop", "gateway.systemd_stop_mark"),
                                            ("ExecStopPost", "gateway.cgroup_cleanup")))
    return {"text": "[Service]\nExecStart=\nExecStart=" + _systemd_command(argv) + hooks
            + "\nEnvironment=" + _systemd_command(env) + "\n", "argv": argv}


def _systemd_dir():
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "systemd/user"


def other_release_pinned(unit_path, checkout) -> bool:
    """Whether ``unit_path`` is pinned to a staged release that ``checkout`` is not part of."""
    try:
        text = (unit_path.parent / f"{unit_path.name}.d" / DROPIN).read_text(encoding="utf-8-sig")
    except OSError:
        return False
    pinned = re.search(r"/releases/([^/\"' ]+)/", text)
    return pinned is not None and f"/releases/{pinned[1]}/" not in f"{checkout}/"


def _read_dropin(path):
    if path.is_symlink():
        raise ValueError(f"Refusing a symbolic link at {path}")
    # Preserve BOMs and line endings so comparison and rollback use the exact on-disk bytes.
    return path.read_bytes().decode("utf-8") if path.exists() else None


def _write_dropin(path, text):
    if text is None:
        path.unlink(missing_ok=True)
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as output:
        tmp = Path(output.name)
        output.write(text)
        output.flush()
        os.fsync(output.fileno())
    try:
        tmp.replace(path)
    finally:
        tmp.unlink(missing_ok=True)


def _apply(paths, before, after, before_argv, after_argv):
    try:
        _replace_dropins(paths, after, after_argv)
    except (*_CHANGE_FAILURES, KeyboardInterrupt) as exc:
        try:
            _replace_dropins(paths, before, before_argv)
        except (*_CHANGE_FAILURES, KeyboardInterrupt) as restore_error:
            raise ServiceRestoreError(
                f"Service change failed ({exc}) and the previous definitions could not be restored "
                f"and verified ({restore_error}). Keep both services stopped and recover with "
                "pantheon fork-runtime services rollback."
            ) from restore_error
        raise


def _replace_dropins(paths, values, expected_argv):
    for path, value in zip(paths, values, strict=True):
        _write_dropin(path, value)
    _user_command("systemctl", "daemon-reload")
    actual = [_snapshot(name) for name in UNITS]
    _stopped(actual)
    if [_read_dropin(path) for path in paths] != values or [list(unit.argv) for unit in actual] != expected_argv:
        raise ValueError("Effective service arguments differ after systemd reload")


def _confirm(units, action, receipt):
    if not (sys.stdin.isatty() and sys.stdout.isatty()):
        raise ValueError("Service changes require an interactive terminal")
    if action == "rollback":
        print("Restore both services to their previous launchers.")
    if receipt:
        print(f"Select {receipt['build']} ({receipt['commit']}, Hermes {receipt['version']}) for both services.")
    print("Both services must remain stopped throughout this operation.")
    for unit in units:
        print(f"  {unit.name}: {unit.state}")
    if input("Apply service definitions? [y/N] ").strip().casefold() != "y":
        raise ValueError("Service change declined")


def _verify_running(root, units, record):
    directory, receipt = _verified(root, record["build"])
    rows = {}
    for unit, expected in zip(units, record["after_argv"], strict=True):
        row = {"state": unit.state, "pid": unit.pid, "verified": False}
        if unit.state == "active" and unit.pid and list(unit.argv) == expected:
            if _running_argv(unit.pid) == expected and _snapshot(unit.name) == unit:
                row.update(verified=True, commit=receipt["commit"], version=receipt["version"])
        rows[unit.name] = row
    return {"build": directory.name, "services": rows}


def _running_argv(pid):
    try:
        return os.fsdecode(Path(f"/proc/{pid}/cmdline").read_bytes()).removesuffix("\0").split("\0")
    except (FileNotFoundError, PermissionError):
        return []


@contextmanager
def service_session(root, *, interactive=True):
    """Serialize unit changes even when callers use different staging stores."""
    if os_family() != "linux":
        raise ValueError("Fork runtime service integration requires Linux systemd")
    directory = _systemd_dir()
    paths = [directory / f"{name}.d" / DROPIN for name in UNITS]
    state = directory / ".hermes-fork-runtime"
    with locked(state):
        yield partial(_service_transaction, root, journal=state / "services.json", paths=paths,
                      interactive=interactive)


def preflight_apply(root):
    """Refuse an automatic apply BEFORE anything is stopped, or return None when it can proceed.

    ``apply`` checks the recovery journal against the drop-ins only once both services are down, so
    a drop-in edited outside this module (e.g. a hand-rolled release switch) turned every one-click
    update into a guaranteed outage: stop, refuse, restart (2026-12-15 Noah). Read-only; safe to
    call with the services running.
    """
    directory = _systemd_dir()
    paths = [directory / f"{name}.d" / DROPIN for name in UNITS]
    journal = directory / ".hermes-fork-runtime" / "services.json"
    try:
        record = json.loads(journal.read_text(encoding="utf-8-sig")) if journal.exists() else None
        before = [_read_dropin(path) for path in paths]
    except (OSError, ValueError) as exc:
        return f"Could not read the backend service definitions: {exc}"
    if record is None:
        if any(text is not None for text in before):
            return "An unmanaged fork runtime override already exists. Reconcile it before updating."
        return None
    if not isinstance(record, dict) or record.get("root") != str(root):
        return "The backend service journal names another staging root. Reconcile it before updating."
    if before != record.get("after"):
        recorded = zip(before, record.get("before") or [], record.get("after") or [])
        if len(before) == len(record.get("before") or []) and all(v in (old, new) for v, old, new in recorded):
            return "Roll back the interrupted service change before installing another build; nothing was stopped."
        return ("The backend services were switched outside the updater (their definitions no longer match "
                "its journal). Reconcile them before updating; nothing was stopped.")
    return None


def services(root, action, build=None):
    with service_session(root) as change:
        return change(action, build)


def _record_matches(record, dropins, argv):
    recorded_dropins = zip(dropins, record["before"], record["after"], strict=True)
    recorded_argv = zip(argv, record["before_argv"], record["after_argv"], strict=True)
    return all(value in (old, new) for value, old, new in recorded_dropins) and all(
        value in (old, new) for value, old, new in recorded_argv
    )


def _plan_apply(root, build, units, record, before, before_argv):
    if record:
        if (before, before_argv) != (record["after"], record["after_argv"]):
            raise ServiceRestoreError("Roll back the interrupted service change before installing another build")
        if record["build"] == build:
            raise ValueError("Both services already select this release")
    elif any(text is not None for text in before):
        raise ValueError("An unmanaged fork runtime override already exists")
    location, receipt = _verified(root, build)
    baseline = record["baseline"] if record else before_argv
    replacements = [_dropin(unit, location, original) for unit, original in zip(units, baseline, strict=True)]
    return {
        "root": str(root), "build": build, "before": before, "before_argv": before_argv,
        "after": [entry["text"] for entry in replacements], "after_argv": [entry["argv"] for entry in replacements],
        "baseline": baseline, "previous": record
    }, receipt


def _read_service_state(action, journal, paths, interactive):
    allow_dirty = action == "rollback"
    automatic_apply = action == "apply" and not interactive
    has_journal = journal.exists()
    try:
        record = json.loads(journal.read_text(encoding="utf-8-sig")) if has_journal else None
        units = [_snapshot(name, allow_dirty=allow_dirty) for name in UNITS]
        if action == "verify":
            return units, record, [], []
        _stopped(units)
        before = [_read_dropin(path) for path in paths]
        before_argv = [list(unit.argv) for unit in units]
        if has_journal and automatic_apply and (
            not isinstance(record, dict) or (before, before_argv) != (record["after"], record["after_argv"])
        ):
            raise ServiceRestoreError("Roll back the interrupted service change before installing another build")
    except ServiceRestoreError:
        raise
    except _CHANGE_FAILURES as exc:
        if automatic_apply:
            raise ServiceRestoreError("Could not verify the service definitions. Keep both services stopped.") from exc
        raise
    return units, record, before, before_argv


def _confirm_service_state(units, paths, before, *, allow_dirty, automatic_apply):
    try:
        if ([_snapshot(unit.name, allow_dirty=allow_dirty) for unit in units] != units
                or [_read_dropin(path) for path in paths] != before):
            raise ValueError("Service definitions or activity changed during confirmation")
    except _CHANGE_FAILURES as exc:
        if automatic_apply:
            raise ServiceRestoreError("Could not recheck the service definitions. Keep both services stopped.") from exc
        raise


def _service_transaction(root, action, build=None, *, journal, paths, interactive):
    allow_dirty = action == "rollback"
    units, record, before, before_argv = _read_service_state(action, journal, paths, interactive)
    if record and record["root"] != str(root):
        raise ValueError("Use the staging root recorded by the previous service change")
    if action == "verify":
        if not record:
            raise ValueError("No fork service installation is recorded")
        return _verify_running(root, units, record)

    if record and not _record_matches(record, before, before_argv):
        raise ValueError("Service definitions changed outside this command")
    if action == "rollback":
        if not record:
            raise ValueError("No previous service definitions are recorded")
        after, after_argv, receipt = record["before"], record["before_argv"], None
        if previous := record["previous"]:
            _, receipt = _verified(root, previous["build"])
    else:
        planned, receipt = _plan_apply(root, build, units, record, before, before_argv)
        after, after_argv = planned["after"], planned["after_argv"]

    if interactive:
        _confirm(units, action, receipt)
    _confirm_service_state(units, paths, before, allow_dirty=allow_dirty,
                           automatic_apply=action == "apply" and not interactive)
    if action == "apply":
        # Commit rollback evidence before changing either effective unit definition.
        _atomic_json(journal, planned)
    try:
        _apply(paths, before, after, before_argv, after_argv)
    except _CHANGE_FAILURES as exc:
        if action == "apply" and not interactive and not isinstance(exc, ServiceRestoreError):
            # If _apply restored the old definitions, allow a fresh attempt. Keep the
            # recovery journal when any part of the original service change remains.
            with suppress(*_CHANGE_FAILURES):
                if ([_read_dropin(path) for path in paths] == before
                        and [list(_snapshot(name).argv) for name in UNITS] == before_argv):
                    _restore_record(journal, record)
        raise
    if action == "rollback":
        _restore_record(journal, record["previous"])
    return {"services": list(UNITS), "release": receipt, "state": "stopped"}


def _restore_record(journal, previous):
    if previous is None:
        journal.unlink()
    else:
        _atomic_json(journal, previous)
