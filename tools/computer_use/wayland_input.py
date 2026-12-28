"""Native Wayland mouse and keyboard input over ``zwlr_virtual_pointer_v1`` and ``zwp_virtual_keyboard_v1``
(Hyprland, Sway and other wlroots-style compositors).

Speaks the Wayland wire format directly, so it needs no compiled bindings, no root and no ``/dev/uinput``. Every public
call ends in a ``wl_display.sync`` round trip: when it returns, the compositor has processed the input, and a protocol
error raises instead of being lost.
"""

from __future__ import annotations

import array
import contextlib
import os
import socket
import struct
import tempfile
import time
from pathlib import Path
from typing import Iterable, Iterator, Optional

BUTTONS = {"left": 0x110, "right": 0x111, "middle": 0x112}  # linux/input-event-codes.h
_AXES = {"up": (0, -1), "down": (0, 1), "left": (1, -1), "right": (1, 1)}
_WHEEL_STEP = 15.0  # logical px per wheel tick, the value libinput reports for a standard mouse
_AXIS_SOURCE_WHEEL = 0

_DISPLAY_ID, _REGISTRY_ID = 1, 2
_POINTER_MANAGER = "zwlr_virtual_pointer_manager_v1"
_KEYBOARD_MANAGER = "zwp_virtual_keyboard_manager_v1"

# evdev key codes for the US layout: (unshifted row, shifted row, first code)
_ROWS = (("1234567890-=", "!@#$%^&*()_+", 2), ("qwertyuiop[]", "QWERTYUIOP{}", 16), ("asdfghjkl;'`", 'ASDFGHJKL:"~', 30),
         ("\\zxcvbnm,./", "|ZXCVBNM<>?", 43), (" ", "", 57), ("\n", "", 28), ("\t", "", 15))
_CHARS = {char: (first + i, shifted) for plain, upper, first in _ROWS
          for shifted, row in ((False, plain), (True, upper)) for i, char in enumerate(row)}
_NAMED_KEYS = {
    "escape": 1, "esc": 1, "backspace": 14, "tab": 15, "return": 28, "enter": 28, "space": 57, "capslock": 58,
    "home": 102, "up": 103, "pageup": 104, "page_up": 104, "left": 105, "right": 106, "end": 107, "down": 108,
    "pagedown": 109, "page_down": 109, "insert": 110, "delete": 111, "del": 111, "plus": 13, "minus": 12,
    **{f"f{n}": 58 + n for n in range(1, 11)}, "f11": 87, "f12": 88}
# name -> (evdev code, xkb real-modifier mask)
_MODIFIERS = {"shift": (42, 1), "ctrl": (29, 4), "control": (29, 4), "alt": (56, 8), "option": (56, 8),
              **dict.fromkeys(("super", "win", "windows", "meta", "cmd", "command"), (125, 64))}
_SPARE_CODES = tuple(range(183, 195))  # F13-F24: carry characters the US layout lacks, a dozen at a time


class WaylandError(RuntimeError):
    """The compositor is unreachable, lacks the protocol, or rejected a request."""


def _socket_path() -> str:
    display = os.environ.get("WAYLAND_DISPLAY") or "wayland-0"
    if os.path.isabs(display):
        return display
    if not (runtime := os.environ.get("XDG_RUNTIME_DIR")):
        raise WaylandError("XDG_RUNTIME_DIR is not set, so the Wayland socket cannot be located")
    return str(Path(runtime) / display)


def _string(value: str) -> bytes:
    raw = value.encode() + b"\0"
    return struct.pack("=I", len(raw)) + raw + b"\0" * (-len(raw) % 4)


def _fixed(value: float) -> int:
    return round(value * 256)


class _VirtualDevice:
    """A compositor connection holding one virtual input device on the user's seat."""

    manager = ""

    def __init__(self, timeout: float = 3.0, socket_path: Optional[str] = None) -> None:
        self._next_id = _REGISTRY_ID + 1
        self._buffer = b""
        self._globals: dict[str, tuple[int, int]] = {}
        self._held: list[int] = []
        self._sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self._sock.settimeout(timeout)
        try:
            self._sock.connect(socket_path or _socket_path())
            self._send(_DISPLAY_ID, 1, struct.pack("=I", _REGISTRY_ID))  # wl_display.get_registry
            self._roundtrip()
            if self.manager not in self._globals:
                raise WaylandError(f"this compositor does not offer {self.manager}")
            manager = self._bind(self.manager, 1)
            seat = self._bind("wl_seat", 1) if "wl_seat" in self._globals else 0
            self._device = self._new_id()
            self._send(manager, 0, struct.pack("=II", seat, self._device))  # create_virtual_pointer / _keyboard
            self._roundtrip()
        except OSError as exc:
            self._sock.close()
            raise WaylandError(f"cannot talk to the Wayland compositor: {exc}") from exc
        except WaylandError:
            self._sock.close()
            raise

    # ── wire ────────────────────────────────────────────────────────────────
    def _new_id(self) -> int:
        self._next_id += 1
        return self._next_id - 1

    def _send(self, obj: int, opcode: int, payload: bytes = b"", fd: Optional[int] = None) -> None:
        message = struct.pack("=II", obj, (len(payload) + 8) << 16 | opcode) + payload
        if fd is not None:  # the descriptor rides on the first byte; sendall covers the rest
            rights = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [fd]))]
            message = message[self._sock.sendmsg([message], rights):]
        self._sock.sendall(message)

    def _bind(self, interface: str, version: int) -> int:
        name, _ = self._globals[interface]
        new = self._new_id()
        self._send(_REGISTRY_ID, 0, struct.pack("=I", name) + _string(interface) + struct.pack("=II", version, new))
        return new

    def _read_event(self) -> tuple[int, int, bytes]:
        while True:
            if len(self._buffer) >= 8:
                obj, word = struct.unpack_from("=II", self._buffer)
                size = word >> 16
                if len(self._buffer) >= size:
                    body, self._buffer = self._buffer[8:size], self._buffer[size:]
                    return obj, word & 0xFFFF, body
            if not (chunk := self._sock.recv(65536)):
                raise WaylandError("the Wayland compositor closed the connection")
            self._buffer += chunk

    def _roundtrip(self) -> None:
        callback = self._new_id()
        self._send(_DISPLAY_ID, 0, struct.pack("=I", callback))  # wl_display.sync
        while True:
            obj, opcode, body = self._read_event()
            if obj == callback:
                return
            if obj == _DISPLAY_ID and opcode == 0:
                bad, code, length = struct.unpack_from("=III", body)
                raise WaylandError(f"protocol error {code} on object {bad}: {body[12:11 + length].decode(errors='replace')}")
            if obj == _REGISTRY_ID and opcode == 0:
                name, length = struct.unpack_from("=II", body)
                version = struct.unpack_from("=I", body, 8 + length + (-length % 4))[0]
                self._globals.setdefault(body[8:7 + length].decode(), (name, version))

    @staticmethod
    def _now() -> int:
        return int(time.monotonic() * 1000) & 0xFFFFFFFF

    # ── lifecycle ───────────────────────────────────────────────────────────
    def release_all(self) -> None:
        raise NotImplementedError

    def close(self) -> None:
        """Release anything held, then disconnect; the compositor drops the device with the connection."""
        try:
            self.release_all()
        except (OSError, WaylandError):
            pass
        finally:
            self._sock.close()

    def __enter__(self):
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()


class VirtualPointer(_VirtualDevice):
    """A virtual mouse. Coordinates are logical pixels in the compositor's global layout."""

    manager = _POINTER_MANAGER

    def _frame(self) -> None:
        self._send(self._device, 4)

    def _button(self, code: int, pressed: bool) -> None:
        self._send(self._device, 2, struct.pack("=III", self._now(), code, int(pressed)))
        self._frame()
        if pressed:
            self._held.append(code)
        elif code in self._held:
            self._held.remove(code)

    def move(self, x: float, y: float, layout: tuple[int, int, int, int]) -> None:
        """Move to global ``(x, y)``. ``layout`` is the ``(x, y, w, h)`` box around every monitor; its origin is
        negative when a monitor sits left of or above the primary one."""
        left, top, width, height = layout
        if not (left <= x < left + width and top <= y < top + height):
            raise ValueError(f"({x}, {y}) is outside the desktop {layout}")
        self._send(self._device, 1, struct.pack("=IIIII", self._now(), round(x - left), round(y - top), width, height))
        self._frame()
        self._roundtrip()

    def click(self, button: str = "left", count: int = 1) -> None:
        code = BUTTONS[button]
        for _ in range(count):
            self._button(code, True)
            self._button(code, False)
        self._roundtrip()

    def press(self, button: str = "left") -> None:
        self._button(BUTTONS[button], True)
        self._roundtrip()

    def release_all(self) -> None:
        """Let go of every held button. Safe to call at any time; this is what an interrupted drag relies on."""
        for code in list(self._held):
            self._button(code, False)
        self._roundtrip()

    def scroll(self, direction: str, ticks: int = 3) -> None:
        axis, sign = _AXES[direction]
        for _ in range(ticks):
            self._send(self._device, 5, struct.pack("=I", _AXIS_SOURCE_WHEEL))
            self._send(self._device, 7, struct.pack("=IIii", self._now(), axis, _fixed(sign * _WHEEL_STEP), sign))
            self._frame()
        self._roundtrip()


def _keymap(extra: str = "") -> bytes:
    spare = "".join(f"key <FK{13 + i}> {{ type[group1] = \"ONE_LEVEL\", symbols[group1] = [ U{ord(char):04X} ] }}; "
                    for i, char in enumerate(extra))
    return ('xkb_keymap { xkb_keycodes { include "evdev+aliases(qwerty)" }; xkb_types { include "complete" }; '
            'xkb_compatibility { include "complete" }; '
            f'xkb_symbols {{ include "pc+us+inet(evdev)" {spare}}}; }};').encode() + b"\0"


class VirtualKeyboard(_VirtualDevice):
    """A virtual US keyboard with real key codes, so shortcuts work in apps that read codes instead of symbols."""

    manager = _KEYBOARD_MANAGER

    def __init__(self, timeout: float = 3.0, socket_path: Optional[str] = None) -> None:
        super().__init__(timeout, socket_path)
        self._load_keymap()

    def _load_keymap(self, extra: str = "") -> None:
        data = _keymap(extra)
        with tempfile.TemporaryFile() as handle:
            handle.write(data)
            handle.flush()
            self._send(self._device, 0, struct.pack("=II", 1, len(data)), fd=handle.fileno())  # 1 = xkb_v1
            self._roundtrip()

    def _key(self, code: int, pressed: bool) -> None:
        self._send(self._device, 1, struct.pack("=III", self._now(), code, int(pressed)))
        if pressed:
            self._held.append(code)
        elif code in self._held:
            self._held.remove(code)

    def _modifiers(self, mask: int) -> None:
        self._send(self._device, 2, struct.pack("=IIII", mask, 0, 0, 0))

    def _tap(self, code: int, modifiers: tuple[tuple[int, int], ...] = ()) -> None:
        mask = 0
        for modifier, bit in modifiers:
            mask |= bit
            self._key(modifier, True)
            self._modifiers(mask)
        self._key(code, True)
        self._key(code, False)
        for modifier, bit in reversed(modifiers):
            mask &= ~bit
            self._key(modifier, False)
            self._modifiers(mask)

    def type_text(self, text: str) -> None:
        """Type any text. Characters missing from the US layout are mapped onto F13-F24 in batches."""
        text, extra = text.replace("\r\n", "\n").replace("\r", "\n"), ""
        for char in text:
            if char in _CHARS:
                code, shifted = _CHARS[char]
                self._tap(code, (_MODIFIERS["shift"],) if shifted else ())
                continue
            if char not in extra:
                extra = char if len(extra) == len(_SPARE_CODES) else extra + char
                self._roundtrip()
                self._load_keymap(extra)
            self._tap(_SPARE_CODES[extra.index(char)])
        self._roundtrip()
        if extra:
            self._load_keymap()

    def press_combo(self, keys: str) -> None:
        """Press a combination such as ``ctrl+shift+t`` or ``return``; ``ValueError`` names a key it does not know."""
        *names, last = [part.strip().lower() for part in keys.split("+")]
        if (unknown := next((n for n in names if n not in _MODIFIERS), None)) is not None:
            raise ValueError(f"unknown modifier {unknown!r} in {keys!r}")
        modifiers = tuple(_MODIFIERS[n] for n in names)
        if last in _MODIFIERS:
            code = _MODIFIERS[last][0]
        elif last in _NAMED_KEYS:
            code = _NAMED_KEYS[last]
        elif last in _CHARS:
            code, shifted = _CHARS[last]
            if shifted and _MODIFIERS["shift"] not in modifiers:
                modifiers += (_MODIFIERS["shift"],)
        else:
            raise ValueError(f"unknown key {last!r} in {keys!r}")
        self._tap(code, modifiers)
        self._roundtrip()

    @contextlib.contextmanager
    def holding(self, names: Iterable[str]) -> Iterator[None]:
        """Hold modifier keys while the pointer acts."""
        if not (modifiers := [_MODIFIERS[name.lower()] for name in names if name.lower() != "fn"]):
            yield
            return
        mask = 0
        try:
            for code, bit in modifiers:
                mask |= bit
                self._key(code, True)
            self._modifiers(mask)
            self._roundtrip()
            yield
        finally:
            self.release_all()

    def release_all(self) -> None:
        """Let go of every key and modifier. Safe to call at any time."""
        for code in list(self._held):
            self._key(code, False)
        self._modifiers(0)
        self._roundtrip()
