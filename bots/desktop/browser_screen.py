"""The screen the agent's browser is really on, when that is not the Bot Desktop.

``browser.cdp_url`` / ``/browser connect`` attach the agent to a Chrome someone else launched, and that
Chrome keeps the DISPLAY it was started with. A viewer that always dials the Bot Desktop then shows an
empty desktop while the agent works on another X server. This module names that X server and streams it.

Attachment only: nothing here launches, moves or stops a browser; on request it opens one window in the
browser already running, which starts with none and closes its last one between jobs. A display counts only when a virtual X
server (Xvfb / Xvnc) this user runs owns it, so a CDP browser on someone's physical desktop is never streamed.
"""

from __future__ import annotations

import json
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

import psutil
import requests
from websockets.sync.client import connect

from agent.proxy_bypass import loopback_connect_kwargs
from bots.desktop import runtime
from browser import session_cdp
from hermes_constants import hermes_home_key
from terminal_backends.local import served_profile_child_env

BROWSER = "browser"
DESKTOP = "desktop"

_VIRTUAL_SERVERS = frozenset({"Xvfb", "Xvnc", "Xtigervnc"})
_LOOPBACK = frozenset({"127.0.0.1", "localhost", "::1"})
_CACHE_S = 3.0
_MAX_TABS = 256
_PID = re.compile(r'\("([^"]+)",pid=(\d+)')
_GEOMETRY = re.compile(r"(\d+)x(\d+)(?:x\d+)?")
# no-tmp: ok — the X server's own fixed socket path, matched and never created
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
    size: Optional[tuple[int, int]] = None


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


def _server_args(pid: int) -> tuple[Optional[str], Optional[tuple[int, int]]]:
    """The X server's ``-auth`` file and screen size (``-screen 0 WxHxD`` / ``-geometry WxH``)."""
    try:
        argv = psutil.Process(pid).cmdline()
    except psutil.Error:
        return None, None
    auth = next((argv[i + 1] for i, arg in enumerate(argv[:-1]) if arg == "-auth"), None)
    size = next((match for arg in argv if (match := _GEOMETRY.fullmatch(arg))), None)
    return auth, (int(size[1]), int(size[2])) if size else None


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
            return BrowserScreen(f":{number}", port, *_server_args(server_pid))
    return None


def _attached() -> Optional[BrowserScreen]:
    """The virtual screen of the active profile's CDP browser; None when it is remote, headless or on a
    physical display."""
    if not sys.platform.startswith("linux"):
        return None
    port = _loopback_port(session_cdp.get_cdp_override_raw())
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
    screen = _attached()
    return None if screen is None or runtime.published_env().get("DISPLAY") == screen.display else screen


def viewable() -> bool:
    """Whether the attached browser is on any screen a human can take over from the viewer."""
    return _attached() is not None


def missing_binary() -> Optional[str]:
    return None if shutil.which("x11vnc") else "x11vnc"


def has_window(screen: BrowserScreen) -> bool:
    """Whether the browser has a page open. Without one its screen is plain black. True when it does not answer:
    the stream then shows whatever is there."""
    url = f"http://127.0.0.1:{screen.port}/json/list"
    try:
        targets = requests.get(url, timeout=2, **session_cdp.loopback_request_kwargs(url)).json()
        return any(target.get("type") == "page" for target in targets)
    except (requests.RequestException, ValueError):
        return True


def open_window(screen: BrowserScreen) -> None:
    """Open a new tab page over the whole screen, unless a page is already open. There is no window manager to
    maximize it, so it is created at the screen's size."""
    if has_window(screen):
        return
    url = f"http://127.0.0.1:{screen.port}/json/version"
    endpoint = requests.get(url, timeout=3, **session_cdp.loopback_request_kwargs(url)).json()["webSocketDebuggerUrl"]
    params: dict[str, object] = {"url": "chrome://newtab/", "newWindow": True}
    if screen.size is not None:
        params |= {"left": 0, "top": 0, "width": screen.size[0], "height": screen.size[1]}
    with connect(endpoint, open_timeout=5, close_timeout=2, **loopback_connect_kwargs(endpoint)) as ws:
        ws.send(json.dumps({"id": 1, "method": "Target.createTarget", "params": params}))
        reply = json.loads(ws.recv(timeout=10))
    if "error" in reply:
        raise RuntimeError(f"the browser did not open a window: {reply['error'].get('message')}")


def screens(desktop_running: bool, desktop_display: Optional[str]) -> list[dict[str, object]]:
    """What a viewer can open now, the agent's browser first."""
    out: list[dict[str, object]] = []
    if (browser := resolve()) is not None:
        out.append({"id": BROWSER, "display": browser.display, "missing": missing_binary(),
                    "open": has_window(browser)})
    if desktop_running:
        out.append({"id": DESKTOP, "display": desktop_display, "missing": None, "open": True})
    return out


def open_stream(screen: BrowserScreen) -> tuple[socket.socket, subprocess.Popen]:
    """An RFB stream of ``screen`` over a private socketpair: no port, no password, nobody else can dial it.
    x11vnc serves this one viewer and exits with it; the X server and the browser are untouched."""
    ours, theirs = socket.socketpair()
    argv = ["x11vnc", "-inetd", "-norc", "-quiet", "-nopw", "-shared", "-display", screen.display,
            "-xkb", "-add_keysyms", "-repeat", "-noipv6", "-nolookup", "-noprimary",
            "-wait", "10", "-defer", "5", "-o", "/dev/null"]
    if screen.xauthority:
        argv += ["-auth", screen.xauthority]
    env = {**served_profile_child_env(inherit_credentials=False), "DISPLAY": screen.display}
    # x11vnc refuses an X display while the environment names a Wayland session.
    for name in ("WAYLAND_DISPLAY", "XDG_SESSION_TYPE"):
        env.pop(name, None)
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
    home = hermes_home_key()
    with _lock:
        target = _tabs.get((home, task_id or "")) or _tabs.get((home, ""))
    if target is None or not re.fullmatch(r"[A-Za-z0-9-]+", target):
        return False
    url = f"http://127.0.0.1:{screen.port}/json/activate/{target}"
    try:
        return requests.get(url, timeout=3, **session_cdp.loopback_request_kwargs(url)).ok
    except requests.RequestException:
        return False
