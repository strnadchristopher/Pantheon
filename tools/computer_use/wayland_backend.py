"""Computer use on a native Wayland desktop: Hyprland for windows, ``grim`` for pixels, :mod:`wayland_input` for input.

A Wayland compositor delivers input only to what is focused or under the pointer, so every action here is a foreground
action: the target window is focused first and the user's own pointer moves. Results say so (``path``,
``delivery_mode``) and report ``unverifiable``, because the compositor confirms delivery, never what the app did with it.

The person at the desk can stop it: while a backend runs, a shortcut on that desktop (``stop_key``) toggles a flag file
that is checked before every capture and action and at every step of a drag. Only the shortcut clears it.
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Optional

from tools.computer_use.backend import ActionResult, CaptureResult, ComputerUseBackend
from tools.computer_use.wayland_input import VirtualKeyboard, VirtualPointer, WaylandError

_COMMAND_TIMEOUT = 5.0
_DEFAULT_MAX_DIMENSION = 1456
_DRAG_STEPS = 12
_STOP_FLAG = "pantheon-computer-use.stopped"
_SCREEN_TARGETS = {"screen", "desktop"}
_NOTE = "native Wayland capture: no element indices here, act with coordinate=[x, y] read from this image"


class StoppedByUser(RuntimeError):
    """The person at the desktop pressed the stop shortcut."""


class ScreenLocked(RuntimeError):
    """The desktop is locked, so nothing can be seen or done there."""


@dataclass(frozen=True)
class _View:
    """Where the last image came from: global logical origin and size, and image pixels per logical pixel."""

    x: int
    y: int
    width: int
    height: int
    scale: float

    def to_global(self, x: float, y: float) -> tuple[float, float]:
        gx, gy = self.x + x / self.scale, self.y + y / self.scale
        if not (self.x <= gx < self.x + self.width and self.y <= gy < self.y + self.height):
            raise ValueError(f"({x}, {y}) is outside the last capture")
        return gx, gy


def session_env() -> Optional[dict[str, str]]:
    """The running Hyprland session's environment, found from its runtime directory because a service process does not
    inherit it. ``None`` when no Hyprland session is reachable."""
    runtime = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"  # windows-footgun: ok — Wayland is Linux-only
    wanted = os.environ.get("HYPRLAND_INSTANCE_SIGNATURE")
    try:
        instances = sorted((p for p in (Path(runtime) / "hypr").iterdir() if (p / ".socket.sock").exists()),
                           key=lambda p: (p.name == wanted, p.stat().st_mtime), reverse=True)
    except OSError:
        return None
    for instance in instances:
        try:
            pid, display = (instance / "hyprland.lock").read_text(encoding="utf-8-sig").split()[:2]
        except (OSError, ValueError):
            continue
        if Path(f"/proc/{pid}").exists() and (Path(runtime) / display).exists():
            return {"XDG_RUNTIME_DIR": runtime, "WAYLAND_DISPLAY": display, "HYPRLAND_INSTANCE_SIGNATURE": instance.name}
    return None


def is_supported() -> bool:
    return bool(shutil.which("grim") and shutil.which("hyprctl") and session_env())


class WaylandBackend(ComputerUseBackend):
    def __init__(self, max_dimension: int = _DEFAULT_MAX_DIMENSION, stop_key: str = "SUPER+SHIFT+ESCAPE") -> None:
        self._max_dimension = max_dimension
        self._stop_key = stop_key
        self._bound = False
        self._env: dict[str, str] = {}
        self._pointer: Optional[VirtualPointer] = None
        self._keyboard: Optional[VirtualKeyboard] = None
        self._view: Optional[_View] = None
        self._window: Optional[str] = None  # Hyprland address of the sticky target; None = the whole screen
        # Read by tool.py: the target guard, and the exact window for capture_after.
        self._last_app: Optional[str] = None
        self._last_target: Optional[dict[str, Any]] = None

    # ── lifecycle ───────────────────────────────────────────────────────────
    def start(self) -> None:
        if (env := session_env()) is None:
            raise RuntimeError("no running Hyprland session was found for this user")
        self._env = env
        socket_path = str(Path(env["XDG_RUNTIME_DIR"]) / env["WAYLAND_DISPLAY"])
        self._pointer = VirtualPointer(socket_path=socket_path)
        try:
            self._keyboard = VirtualKeyboard(socket_path=socket_path)
        except WaylandError:
            self.stop()
            raise
        self._bind_stop_key()

    def _flag(self) -> Path:
        return Path(self._env["XDG_RUNTIME_DIR"]) / _STOP_FLAG

    def _check_stop(self) -> None:
        if self._flag().exists():
            raise StoppedByUser(f"the user stopped computer use at the desktop; do not retry. They resume it with {self._stop_key}")

    def _check_ready(self) -> None:
        """Refuse on a locked screen: the lock takes every key, so typing would land in the password prompt."""
        self._check_stop()
        if self._query("locked")["locked"]:
            raise ScreenLocked("the desktop is locked; do not retry until the user has unlocked it")

    def _bind_stop_key(self) -> None:
        """Bind the toggle for this session only; the user's config is not touched. Another running backend's binding
        is reused, and a key the user already bound to something else is an error, never overridden."""
        *names, key = self._stop_key.upper().split("+")
        mask = sum({"SHIFT": 1, "CTRL": 4, "ALT": 8, "SUPER": 64}[name] for name in names)
        taken = [b for b in self._query("binds") if b["modmask"] == mask and b["key"].upper() == key and not b["submap"]]
        if any(_STOP_FLAG in f"{b['arg']} {b.get('description', '')}" for b in taken):
            return
        if taken:
            self.stop()
            raise RuntimeError(f"{self._stop_key} is already bound on this desktop; set computer_use.wayland.stop_key to a free one")
        flag = self._flag()
        command = (f"if [ -e {flag} ]; then rm -f {flag}; hyprctl notify 1 3000 0 Computer use resumed; "
                   f"else touch {flag}; hyprctl notify 0 5000 0 Computer use stopped; fi")
        spec = " + ".join((*names, key))
        for argv in (("keyword", "bindd", f"{' '.join(names)},{key},{_STOP_FLAG},exec,{command}"),
                     ("eval", f"hl.bind('{spec}', hl.dsp.exec_cmd('{command}'), {{ description = '{_STOP_FLAG}' }})")):
            self._run("hyprctl", *argv)
            if any(b["modmask"] == mask and b["key"].upper() == key for b in self._query("binds")):
                self._bound = True
                return
        self.stop()
        raise RuntimeError("the stop shortcut could not be bound, so computer use will not start")

    def _unbind_stop_key(self) -> None:
        *names, key = self._stop_key.upper().split("+")
        self._bound = False
        for argv in (("keyword", "unbind", f"{' '.join(names)},{key}"),
                     ("eval", f"hl.unbind('{' + '.join((*names, key))}')")):
            try:
                self._run("hyprctl", *argv)
            except (RuntimeError, OSError, subprocess.TimeoutExpired):
                continue  # the other config language's form

    def stop(self) -> None:
        if self._bound:
            self._unbind_stop_key()
        for device in (self._pointer, self._keyboard):
            if device is not None:
                device.close()
        self._pointer = self._keyboard = None

    def is_available(self) -> bool:
        return is_supported()

    # ── compositor ──────────────────────────────────────────────────────────
    def _run(self, *argv: str) -> bytes:
        # Only what these tools need: the agent process holds credentials they have no use for.
        env = {"PATH": os.environ.get("PATH", os.defpath), **self._env}
        done = subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, check=False, env=env, timeout=_COMMAND_TIMEOUT)
        if done.returncode:
            raise RuntimeError(f"{argv[0]} failed: {(done.stderr or done.stdout).decode(errors='replace').strip()}")
        return done.stdout

    def _query(self, what: str) -> Any:
        return json.loads(self._run("hyprctl", "-j", what))

    def _clients(self) -> list[dict[str, Any]]:
        """Mapped windows, most recently focused first."""
        return sorted((c for c in self._query("clients") if c.get("mapped", True) and not c.get("hidden")),
                      key=lambda c: c["focusHistoryID"] if c["focusHistoryID"] >= 0 else 1 << 30)

    def _layout(self) -> tuple[int, int, int, int]:
        """The box around every monitor, in logical pixels."""
        boxes = []
        for m in self._query("monitors"):
            width, height = m["width"] / m["scale"], m["height"] / m["scale"]
            if m["transform"] % 2:  # rotated by 90 or 270 degrees
                width, height = height, width
            boxes.append((m["x"], m["y"], m["x"] + round(width), m["y"] + round(height)))
        if not boxes:
            raise RuntimeError("Hyprland reports no monitors")
        left, top = min(b[0] for b in boxes), min(b[1] for b in boxes)
        return left, top, max(b[2] for b in boxes) - left, max(b[3] for b in boxes) - top

    def _find(self, app: Optional[str], pid: Optional[int], window_id: Optional[int]) -> Optional[dict[str, Any]]:
        clients = self._clients()
        if window_id is not None:
            clients = [c for c in clients if int(c["address"], 16) == window_id]
        if pid is not None:
            clients = [c for c in clients if c["pid"] == pid]
        if app:
            needle = app.strip().lower()
            by_class = [c for c in clients if needle in f"{c['class']} {c.get('initialClass', '')}".lower()]
            clients = by_class or [c for c in clients if needle in c["title"].lower()]
        return clients[0] if clients else None

    def _focus(self, address: str) -> None:
        if (self._query("activewindow") or {}).get("address") == address:
            return
        # hyprlang configs take the classic dispatcher; Lua configs only accept eval.
        for argv in (("dispatch", "focuswindow", f"address:{address}"),
                     ("eval", f"hl.dispatch(hl.dsp.focus({{ window = 'address:{address}' }}))")):
            self._run("hyprctl", *argv)
            for _ in range(10):
                if (self._query("activewindow") or {}).get("address") == address:
                    return
                time.sleep(0.02)
        raise RuntimeError("the target window could not be focused")

    def _set_target(self, client: Optional[dict[str, Any]]) -> None:
        self._window = client["address"] if client else None
        self._last_app = client["class"] if client else None
        self._last_target = {"pid": client["pid"], "window_id": int(client["address"], 16)} if client else None

    # ── reading ─────────────────────────────────────────────────────────────
    def capture(self, mode: str = "som", app: Optional[str] = None, pid: Optional[int] = None,
                window_id: Optional[int] = None) -> CaptureResult:
        self._check_ready()
        whole_screen = bool(app) and app.strip().lower() in _SCREEN_TARGETS
        client = None if whole_screen else self._find(app, pid, window_id)
        if client is None and not whole_screen and (app or pid is not None or window_id is not None):
            raise RuntimeError(f"no open window matches {app or window_id or pid!r}; list_windows shows what is open")
        if client is not None:
            self._focus(client["address"])  # grim reads the composited screen, so a covered window must come up first
            client = next((c for c in self._clients() if c["address"] == client["address"]), client)
            left, top, width, height = self._layout()
            x, y = max(client["at"][0], left), max(client["at"][1], top)
            box = (x, y, min(client["at"][0] + client["size"][0], left + width) - x,
                   min(client["at"][1] + client["size"][1], top + height) - y)
        else:
            box = self._layout()
        self._set_target(client)
        longest = max(box[2], box[3])
        scale = min(1.0, self._max_dimension / longest) if self._max_dimension > 0 else 1.0
        self._view = _View(*box, scale)
        result = CaptureResult(mode=mode, width=round(box[2] * scale), height=round(box[3] * scale), note=_NOTE,
                               app=client["class"] if client else "screen", window_title=client["title"] if client else "")
        if mode != "ax":
            png = self._run("grim", "-t", "png", "-l", "1", "-s", f"{scale:.6f}",
                            "-g", f"{box[0]},{box[1]} {box[2]}x{box[3]}", "-")
            result.png_b64, result.png_bytes_len = base64.b64encode(png).decode(), len(png)
            result.image_mime_type = "image/png"
        return result

    def list_windows(self) -> list[dict[str, Any]]:
        return [{"app": c["class"], "title": c["title"], "pid": c["pid"], "window_id": int(c["address"], 16),
                 "bounds": [*c["at"], *c["size"]], "workspace": c["workspace"]["name"], "xwayland": c["xwayland"],
                 "focused": c["focusHistoryID"] == 0} for c in self._clients()]

    def list_apps(self) -> list[dict[str, Any]]:
        apps: dict[tuple[str, int], int] = {}
        for c in self._clients():
            apps[c["class"], c["pid"]] = apps.get((c["class"], c["pid"]), 0) + 1
        return [{"name": name, "pid": pid, "windows": count} for (name, pid), count in apps.items()]

    # ── acting ──────────────────────────────────────────────────────────────
    def _act(self, action: str, perform) -> ActionResult:
        """Focus the sticky window, act, and always leave no button or key held."""
        try:
            if self._pointer is None or self._keyboard is None:
                raise RuntimeError("the Wayland backend is not started")
            self._check_ready()
            if self._window:
                self._focus(self._window)
            perform(self._pointer, self._keyboard)
        except StoppedByUser as exc:
            return ActionResult(ok=False, action=action, message=str(exc), code="stopped_by_user")
        except ScreenLocked as exc:
            return ActionResult(ok=False, action=action, message=str(exc), code="screen_locked")
        except (RuntimeError, ValueError, OSError, subprocess.TimeoutExpired) as exc:
            return ActionResult(ok=False, action=action, message=str(exc), code="input_failed")
        return ActionResult(ok=True, action=action, effect="unverifiable", path="wayland_virtual_input",
                            delivery_mode="foreground")

    def _point(self, x: Optional[float], y: Optional[float], element: Optional[int]) -> tuple[float, float]:
        if element is not None:
            raise ValueError("this backend has no element indices; pass coordinate=[x, y] from the last capture")
        if x is None or y is None:
            raise ValueError("coordinate=[x, y] is required")
        if self._view is None:
            raise ValueError("capture first, so the coordinate has an image to refer to")
        return self._view.to_global(x, y)

    def click(self, *, element=None, x=None, y=None, button="left", click_count=1, modifiers=None,
              delivery_mode=None, bring_to_front=False) -> ActionResult:
        def perform(pointer: VirtualPointer, keyboard: VirtualKeyboard) -> None:
            pointer.move(*self._point(x, y, element), self._layout())
            with keyboard.holding(modifiers or ()):
                pointer.click(button, click_count)
        return self._act("click", perform)

    def drag(self, *, from_element=None, to_element=None, from_xy=None, to_xy=None, button="left", modifiers=None,
             delivery_mode=None, bring_to_front=False) -> ActionResult:
        def perform(pointer: VirtualPointer, keyboard: VirtualKeyboard) -> None:
            start = self._point(*(from_xy or (None, None)), from_element)
            end, layout = self._point(*(to_xy or (None, None)), to_element), self._layout()
            pointer.move(*start, layout)
            with keyboard.holding(modifiers or ()):
                try:
                    pointer.press(button)
                    for step in range(1, _DRAG_STEPS + 1):  # apps start a drag on motion, not on a jump
                        self._check_stop()
                        part = step / _DRAG_STEPS
                        pointer.move(*(a + (b - a) * part for a, b in zip(start, end)), layout)
                        time.sleep(0.008)
                finally:
                    pointer.release_all()
        return self._act("drag", perform)

    def scroll(self, *, direction, amount=3, element=None, x=None, y=None, modifiers=None, delivery_mode=None,
               bring_to_front=False) -> ActionResult:
        def perform(pointer: VirtualPointer, keyboard: VirtualKeyboard) -> None:
            view = self._view
            at = (x, y) if x is not None or y is not None or view is None else (
                view.width * view.scale / 2, view.height * view.scale / 2)
            pointer.move(*self._point(*at, element), self._layout())
            with keyboard.holding(modifiers or ()):
                pointer.scroll(direction, amount)
        return self._act("scroll", perform)

    def type_text(self, text: str, *, delivery_mode=None, bring_to_front=False) -> ActionResult:
        return self._act("type", lambda _pointer, keyboard: keyboard.type_text(text))

    def key(self, keys: str, *, delivery_mode=None, bring_to_front=False) -> ActionResult:
        return self._act("key", lambda _pointer, keyboard: keyboard.press_combo(keys))

    def focus_app(self, app: str, raise_window: bool = False) -> ActionResult:
        if (client := self._find(app, None, None)) is None:
            return ActionResult(ok=False, action="focus_app", code="window_not_found", message=f"no open window matches {app!r}")
        try:
            self._check_ready()
            self._focus(client["address"])
        except RuntimeError as exc:
            return ActionResult(ok=False, action="focus_app", message=str(exc), code="focus_failed")
        self._set_target(client)
        self._view = None  # coordinates from an older image no longer refer to this window
        return ActionResult(ok=True, action="focus_app", verified=True, effect="confirmed", delivery_mode="foreground",
                            message=f"focused {client['class']}: {client['title']}")

    def set_value(self, value: str, element: Optional[int] = None) -> ActionResult:
        return ActionResult(ok=False, action="set_value", code="unsupported_action",
                            message="set_value needs accessibility elements, which this backend does not read; click the field and type")
