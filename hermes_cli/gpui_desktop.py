"""``pantheon desktop``: launch the installed Pantheon GPUI desktop client.

Pantheon ships one desktop client, the native GPUI app (``apps/desktop-gpui``), installed from the
fork's GitHub release by ``install-gpui.sh`` / ``install-gpui.ps1`` and updated from inside the app.
This command finds that install and starts it detached; it never builds anything.

Install roots (``current`` points at the active release):

- Linux: ``$PANTHEON_GPUI_ROOT``, else ``$XDG_DATA_HOME/pantheon-gpui``, else
  ``~/.local/share/pantheon-gpui``; executable ``current/hermes-desktop-gpui``.
- Windows: ``%LOCALAPPDATA%\\Pantheon\\gpui``; executable ``current\\hermes-desktop-gpui.exe``. Installs made
  before the rename live in ``%LOCALAPPDATA%\\Hermes-Fork\\gpui`` until their next update or reinstall moves them.
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

INSTALL_SH = "https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh"
INSTALL_PS1 = "https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.ps1"


def install_root(environ=None, platform: str | None = None) -> Path | None:
    """The GPUI install root for this platform, or None where Pantheon ships no client (macOS)."""
    environ = os.environ if environ is None else environ
    platform = platform or sys.platform
    if platform == "win32":
        local = environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(local) / "Pantheon" / "gpui"
    if platform.startswith("linux"):
        if environ.get("PANTHEON_GPUI_ROOT"):
            return Path(environ["PANTHEON_GPUI_ROOT"]).expanduser()
        data = environ.get("XDG_DATA_HOME", "").strip()
        return (Path(data).expanduser() if data else Path.home() / ".local" / "share") / "pantheon-gpui"
    return None


def legacy_install_root(environ=None) -> Path:
    """Where Windows installs lived before the Pantheon rename (``%LOCALAPPDATA%\\Hermes-Fork\\gpui``)."""
    environ = os.environ if environ is None else environ
    local = environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
    return Path(local) / "Hermes-Fork" / "gpui"


def installed_executable(environ=None, platform: str | None = None) -> Path | None:
    """The installed client's executable, or None when it is not installed."""
    platform = platform or sys.platform
    root = install_root(environ, platform)
    if root is None:
        return None
    name = "hermes-desktop-gpui.exe" if platform == "win32" else "hermes-desktop-gpui"
    roots = [root] + ([legacy_install_root(environ)] if platform == "win32" else [])
    for candidate in roots:
        exe = candidate / "current" / name
        if exe.is_file() and (platform == "win32" or os.access(exe, os.X_OK)):
            return exe
    return None


def _install_hint(platform: str) -> str:
    if platform == "win32":
        return (f"Install it from PowerShell:\n  Invoke-WebRequest '{INSTALL_PS1}' -OutFile \"$env:TEMP\\install-gpui.ps1\"\n"
                "  powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"$env:TEMP\\install-gpui.ps1\"")
    if platform.startswith("linux"):
        return f"Install it with:\n  curl -fsSL {INSTALL_SH} | bash"
    return "Pantheon ships the desktop client for Linux x64 and Windows x64 only."


def cmd_gui(args) -> int:
    """Start the installed GPUI client detached, forwarding any extra arguments."""
    platform = sys.platform
    exe = installed_executable(platform=platform)
    if exe is None:
        root = install_root(platform=platform)
        where = f" under {root}" if root is not None else ""
        print(f"The Pantheon desktop client is not installed{where}.", file=sys.stderr)
        print(_install_hint(platform), file=sys.stderr)
        return 1
    if getattr(args, "print_path", False):
        print(exe)
        return 0
    extra = list(getattr(args, "client_args", None) or [])
    if extra[:1] == ["--"]:
        extra = extra[1:]
    command = [str(exe), *extra]
    options: dict = {"stdin": subprocess.DEVNULL, "stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL,
                     "cwd": str(exe.parent)}
    if platform == "win32":
        options["creationflags"] = (getattr(subprocess, "DETACHED_PROCESS", 0)
                                    | getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0))
    else:
        options["start_new_session"] = True  # detached-spawn: ok — the desktop client is a separate app that must outlive this CLI
    try:
        subprocess.Popen(command, **options)
    except OSError as exc:
        print(f"Could not start {exe}: {exc}", file=sys.stderr)
        return 1
    print(f"Started the Pantheon desktop client ({exe}).")
    return 0
