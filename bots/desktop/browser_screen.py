"""The screen the agent's browser is really on, when that is not the Bot Desktop.

``browser.cdp_url`` / ``/browser connect`` attach the agent to a Chrome someone else launched, and that
Chrome keeps the DISPLAY it was started with. A viewer that always dials the Bot Desktop then shows an
empty desktop while the agent works on another X server. This module names that X server and streams it.

Attachment only: nothing here launches, moves or stops a browser. A display counts only when a virtual X
server (Xvfb / Xvnc) this user runs owns it, so a CDP browser on someone's physical desktop is never streamed.
"""

from __future__ import annotations

import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from collections import OrderedDict
from dataclasses import dataclass
from typing import Optional
from urllib.parse import urlsplit

BROWSER = "browser"
DESKTOP = "desktop"

_VIRTUAL_SERVERS = frozenset({"Xvfb", "Xvnc", "Xtigervnc"})
_LOOPBACK = frozenset({"127.0.0.1", "localhost", "::1"})
_CACHE_S = 3.0
_MAX_TABS = 256
_PID = re.compile(r'\("([^"]+)",pid=(\d+)')
_X_SOCKET = re.compile(r"@?/tmp/\.X11-unix/X(\d+)$")

_lock = threading.Lock()
_cache: dict[int, tuple[float, Optional[BrowserScreen]]] = {}
# (profile, task) -> the tab that task last drove; the profile's most recent one sits under task "".
_tabs: OrderedDict[tuple[str, str], str] = OrderedDict()


@dataclass(frozen=True)
class BrowserScreen:
    display: str
    port: int  # loopback CDP port
    xauthority: Optional[str] = None


def _ss(*args: str) -> list[str]:
    try:
        out = subprocess.run(["ss", "-H", "-n", "-p", *args], stdin=subprocess.DEVNULL, capture_output=True,
                             text=True, encoding="utf-8", errors="replace", timeout=5, check=False)
    except (OSError, subprocess.SubprocessError):
        return []
    return out.stdout.splitlines()


def _owners(line: str) -> list[tuple[str, int]]:
    return [(name, int(pid)) for name, pid in _PID.findall(line)]


def _display_of(pid: int, lines: list[str]) -> Optional[tuple[str, int]]:
    """``(display number, X server pid)`` of the X connection ``pid`` holds, from ``ss -x -a`` lines.

    The process environment is not evidence (Chrome overwrites it); the socket's peer is."""
    client_peers: set[str] = set()
    servers: list[tuple[str, str, str, int]] = []
    for line in lines:
        cols = line.split()
        if len(cols) < 8 or cols[1] != "ESTAB":
            continue
        path, inode, peer = cols[4], cols[5], cols[7]
        owners = _owners(line)
        if any(owner == pid for _, owner in owners):
            client_peers.add(peer)
        if (match := _X_SOCKET.match(path)) and owners:
            servers.append((inode, match.group(1), *owners[0]))
    for inode, number, name, server_pid in servers:
        if inode in client_peers and name in _VIRTUAL_SERVERS:
            return number, server_pid
    return None


def _server_auth(pid: int) -> Optional[str]:
    import psutil
    try:
        argv = psutil.Process(pid).cmdline()
    except psutil.Error:
        return None
    return next((argv[i + 1] for i, arg in enumerate(argv[:-1]) if arg == "-auth"), None)


def _loopback_port(url: str) -> Optional[int]:
    try:
        parts = urlsplit(url if "://" in url else f"http://{url}")
        return parts.port if parts.hostname in _LOOPBACK else None
    except ValueError:
        return None


def _probe(port: int) -> Optional[BrowserScreen]:
    listeners = [owner for line in _ss("-l", "-t", f"sport = :{port}") for owner in _owners(line)]
    if not listeners:
        return None
    lines = _ss("-x", "-a")
    for _, pid in listeners:
        if (found := _display_of(pid, lines)) is not None:
            number, server_pid = found
            return BrowserScreen(f":{number}", port, _server_auth(server_pid))
    return None


def _attached() -> Optional[BrowserScreen]:
    """The virtual screen of the active profile's CDP browser; None when it is remote, headless or on a
    physical display."""
    if not sys.platform.startswith("linux"):
        return None
    from browser.session_cdp import get_cdp_override_raw
    port = _loopback_port(get_cdp_override_raw())
    if port is None:
        return None
    now = time.monotonic()
    with _lock:
        cached = _cache.get(port)
    if cached is None or now - cached[0] > _CACHE_S:
        cached = (now, _probe(port))
        with _lock:
            _cache[port] = cached
    return cached[1]


def resolve() -> Optional[BrowserScreen]:
    """The attached browser's screen when it is a different one from this profile's Bot Desktop."""
    from bots.desktop.runtime import published_env
    screen = _attached()
    return None if screen is None or published_env().get("DISPLAY") == screen.display else screen


def viewable() -> bool:
    """Whether the attached browser is on any screen a human can take over from the viewer."""
    return _attached() is not None


def missing_binary() -> Optional[str]:
    return None if shutil.which("x11vnc") else "x11vnc"


def screens(desktop_running: bool, desktop_display: Optional[str]) -> list[dict[str, object]]:
    """What a viewer can open now, the agent's browser first."""
    out: list[dict[str, object]] = []
    if (browser := resolve()) is not None:
        out.append({"id": BROWSER, "display": browser.display, "missing": missing_binary()})
    if desktop_running:
        out.append({"id": DESKTOP, "display": desktop_display, "missing": None})
    return out


def open_stream(screen: BrowserScreen) -> tuple[socket.socket, subprocess.Popen]:
    """An RFB stream of ``screen`` over a private socketpair: no port, no password, nobody else can dial it.
    x11vnc serves this one viewer and exits with it; the X server and the browser are untouched."""
    ours, theirs = socket.socketpair()
    argv = ["x11vnc", "-inetd", "-norc", "-quiet", "-nopw", "-shared", "-display", screen.display,
            "-xkb", "-add_keysyms", "-repeat", "-noipv6", "-nolookup", "-noprimary",
            "-wait", "15", "-defer", "10", "-o", "/dev/null"]
    if screen.xauthority:
        argv += ["-auth", screen.xauthority]
    from browser.session import build_browser_env
    env = {**build_browser_env(), "DISPLAY": screen.display}
    try:
        proc = subprocess.Popen(argv, stdin=theirs, stdout=theirs, stderr=subprocess.DEVNULL, env=env, close_fds=True)
    except OSError:
        ours.close()
        raise
    finally:
        theirs.close()
    return ours, proc


# ── The tab a chat is driving ────────────────────────────────────────────────────────────────────────

def remember_tab(task_id: Optional[str], target_id: Optional[str]) -> None:
    if not target_id:
        return
    from hermes_constants import hermes_home_key
    home = hermes_home_key()
    with _lock:
        for key in ((home, ""), (home, task_id or "default")):
            _tabs.pop(key, None)
            _tabs[key] = target_id
        while len(_tabs) > _MAX_TABS:
            _tabs.popitem(last=False)


def show_tab(screen: BrowserScreen, task_id: Optional[str]) -> bool:
    """Bring the tab ``task_id`` last drove (else the profile's last driven tab) to the front, so the
    viewer opens on the page the agent is talking about. False when there is none or it is closed."""
    import requests
    from browser.session_cdp import loopback_request_kwargs
    from hermes_constants import hermes_home_key
    home = hermes_home_key()
    with _lock:
        target = _tabs.get((home, task_id or "")) or _tabs.get((home, ""))
    if target is None or not re.fullmatch(r"[A-Za-z0-9-]+", target):
        return False
    url = f"http://127.0.0.1:{screen.port}/json/activate/{target}"
    try:
        return requests.get(url, timeout=3, **loopback_request_kwargs(url)).ok
    except requests.RequestException:
        return False
