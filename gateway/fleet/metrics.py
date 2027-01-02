"""What a machine tells the scheduler about itself. Window titles and program names never leave it.

``None`` always means "this machine cannot tell", never "free"."""
from __future__ import annotations

import ctypes
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import socket
import subprocess
import sys
import time

IN_USE_SECONDS = 600         # the same rule as the scheduler's ``watcher.in_use``
GATE_SECONDS = 30
GPU_MIN_VRAM = 4 * 1024 ** 3  # a laptop's built-in graphics are not a GPU to schedule
MAC = sys.platform == 'darwin'
_GATE = '~/.config/compute-scheduler/gpu-free'
_GRAPHICS = '/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices'
_GAMES = re.compile(r'gamescope|steam_app_\d+|.*\.exe', re.IGNORECASE)
_TOOLS = ('cargo', 'gamescope', 'node', 'pnpm', 'uv', 'docker', 'podman', 'ffmpeg')


def _output(*argv, seconds=5):
    try:
        done = subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, timeout=seconds, check=False)
        return done.stdout if done.returncode == 0 else b''
    except (OSError, subprocess.TimeoutExpired):
        return b''


def _number(path):
    try:
        return int(Path(path).read_text(encoding='utf-8-sig'))
    except (OSError, ValueError):
        return 0


def features():
    """Which of a fixed list of things this machine has."""
    home = Path.home()
    folders = [*os.get_exec_path(), str(home / '.cargo/bin'), str(home / '.local/bin'), '/opt/homebrew/bin', '/usr/local/bin']
    found = [name for name in _TOOLS if shutil.which(name, path=os.pathsep.join(folders))]
    if MAC and Path('/Applications/Xcode.app').is_dir():
        found.append('xcode')
    if _card():
        found.append('gpu')
    return sorted(found)


def _ram():
    if not MAC:
        fields = dict(line.split(':', 1) for line in Path('/proc/meminfo').read_text(encoding='utf-8-sig').splitlines())
        return tuple(int(fields[key].split()[0]) * 1024 for key in ('MemTotal', 'MemAvailable'))
    pages = {}
    for line in _output('/usr/bin/vm_stat').decode().splitlines()[1:]:
        name, _, value = line.partition(':')
        if value.strip(' .').isdigit():
            pages[name] = int(value.strip(' .'))
    free = sum(pages.get(name, 0) for name in ('Pages free', 'Pages inactive', 'Pages speculative', 'Pages purgeable'))
    return os.sysconf('SC_PAGE_SIZE') * os.sysconf('SC_PHYS_PAGES'), free * os.sysconf('SC_PAGE_SIZE')


def _card():
    cards = [card for card in Path('/sys/class/drm').glob('card[0-9]*/device')
             if _number(card / 'mem_info_vram_total') >= GPU_MIN_VRAM]
    return max(cards, key=lambda card: _number(card / 'mem_info_vram_total'), default=None)


def _calling():
    """Something listens to a real microphone. A recorder of what the speakers play does not count."""
    try:
        listening, sources = (json.loads(_output('pactl', '-f', 'json', 'list', kind) or b'[]') for kind in ('source-outputs', 'sources'))
    except ValueError:
        return False
    microphones = {source['index'] for source in sources if source['properties'].get('device.class') == 'sound'}
    return any(stream['source'] in microphones and not stream.get('corked') for stream in listening)


class _Hyprland:
    """The compositor's own socket: no program is started to ask it."""

    def __init__(self):
        self.cursor, self.moved = None, time.monotonic() - IN_USE_SECONDS

    def _ask(self, question):
        runtime = Path(os.environ.get('XDG_RUNTIME_DIR') or f'/run/user/{os.getuid()}') / 'hypr'  # windows-footgun: ok — runs on Linux and macOS only
        try:
            # The person's session is the oldest that still answers; a test compositor is started later.
            for folder in sorted(runtime.iterdir(), key=lambda item: item.stat().st_mtime):
                try:
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as link:
                        link.settimeout(2)
                        link.connect(str(folder / '.socket.sock'))
                        link.sendall(question)
                        return b''.join(iter(lambda: link.recv(65536), b''))
                except OSError:
                    continue
        except OSError:
            pass
        return None

    def _on_screen(self):
        """What can be seen on any screen, focused or not: whether a window is fullscreen (the same rule as ``hyprland`` in the
        scheduler's ``remote.py``), and whether one is a game. A game keeps the pointer still and need not be fullscreen."""
        try:
            monitors, workspaces, windows = (json.loads(self._ask(question) or b'[]')
                                             for question in (b'j/monitors', b'j/workspaces', b'j/clients'))
        except ValueError:
            return False, False
        shown = {monitor[kind]['name'] for monitor in monitors for kind in ('activeWorkspace', 'specialWorkspace')}
        return (any(workspace['hasfullscreen'] and workspace['name'] in shown for workspace in workspaces),
                any(_GAMES.fullmatch(window['class']) and window['workspace']['name'] in shown for window in windows))

    def look(self):
        cursor = self._ask(b'cursorpos')
        if cursor is None:
            return None
        now = time.monotonic()
        if self.cursor is not None and cursor != self.cursor:
            self.moved = now
        self.cursor = cursor
        fullscreen, playing = self._on_screen()
        return {'idle_seconds': int(now - self.moved), 'fullscreen': fullscreen, 'playing': playing,
                'calling': _calling(), 'locked': bool(_output('pgrep', '-x', 'hyprlock'))}


class _Mac:
    def __init__(self):
        self._idle = ctypes.CDLL(_GRAPHICS).CGEventSourceSecondsSinceLastEventType
        self._idle.restype, self._idle.argtypes = ctypes.c_double, [ctypes.c_int32, ctypes.c_uint32]

    def look(self):
        # The Mac behind a login window, or shared over the network, has no person at it: `locked` covers both.
        try:
            users = plistlib.loads(_output('/usr/sbin/ioreg', '-n', 'Root', '-d1', '-a')).get('IOConsoleUsers', [])
        except (plistlib.InvalidFileException, ValueError):
            return None
        here = [user for user in users if user.get('kCGSSessionUserIDKey') == os.getuid()  # windows-footgun: ok — runs on Linux and macOS only
                and user.get('kCGSSessionOnConsoleKey')]
        locked = not here or bool(here[0].get('CGSSessionScreenIsLocked'))
        return {'idle_seconds': int(self._idle(1, 0xFFFFFFFF)), 'fullscreen': False, 'playing': False, 'calling': False, 'locked': locked}


class Monitor:
    """Keeps what has to be compared between two looks: the pointer, and the host's own say over its GPU."""

    def __init__(self):
        self._desktop = _Mac() if MAC else _Hyprland()
        self._held, self._gate_at = None, None

    def person(self):
        seen = self._desktop.look()
        if seen is None:
            return None
        needed = seen['calling'] or seen['playing'] and not seen['locked']
        active = needed or not seen['locked'] and (seen['fullscreen'] or seen['idle_seconds'] < IN_USE_SECONDS)
        return {'active': active, 'needed': needed, **seen}

    def _gate(self):
        """Exit 0 of the host's gate means a job may have the GPU. No gate: nobody holds it."""
        gate = os.path.expanduser(_GATE)
        if not os.access(gate, os.X_OK):
            return False
        if self._gate_at is None or time.monotonic() - self._gate_at >= GATE_SECONDS:
            self._gate_at = time.monotonic()
            try:
                self._held = subprocess.run([gate], stdin=subprocess.DEVNULL, capture_output=True, timeout=8,
                                            check=False).returncode != 0
            except (OSError, subprocess.TimeoutExpired):
                self._held = True
        return self._held

    def _gpu(self):
        card = _card()
        return card and {'busy_percent': _number(card / 'gpu_busy_percent'), 'held': self._gate(),
                         'vram_total': _number(card / 'mem_info_vram_total'), 'vram_used': _number(card / 'mem_info_vram_used')}

    def sample(self):
        disk = shutil.disk_usage(Path.home())
        total, free = _ram()
        return {'at': time.time(), 'load1': round(os.getloadavg()[0], 2), 'cpus': os.cpu_count() or 1,
                'ram_total': total, 'ram_free': free, 'disk_total': disk.total, 'disk_free': disk.free,
                'gpu': self._gpu(), 'person': self.person(),
                'xcode_build': bool(_output('/usr/bin/pgrep', '-x', 'xcodebuild|swift-frontend')) if MAC else None}
