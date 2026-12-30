"""The native Wayland computer-use backend, against a fake compositor socket and a scripted Hyprland."""
import json
import socket
import struct
import threading
from unittest.mock import patch

import pytest

from tools.computer_use import tool
from tools.computer_use.wayland_backend import _STOP_FLAG, WaylandBackend, _View
from tools.computer_use.wayland_input import VirtualPointer, WaylandError
from tools.computer_use.wayland_remote import RemoteWaylandBackend

pytestmark = pytest.mark.platforms("linux")

_GLOBALS = ("wl_seat", "zwlr_virtual_pointer_manager_v1")
# Archie's layout in miniature: a rotated monitor left of the primary, another above it.
_MONITORS = [{"x": 0, "y": 0, "width": 2560, "height": 1440, "scale": 1, "transform": 0},
             {"x": 0, "y": -1080, "width": 1920, "height": 1080, "scale": 1, "transform": 0},
             {"x": -1080, "y": 0, "width": 1920, "height": 1080, "scale": 1, "transform": 1}]


@pytest.fixture
def compositor(tmp_path, monkeypatch):
    """Serve one client: advertise ``globals``, answer every sync, record requests as ``(object, opcode, body)``."""
    monkeypatch.chdir(tmp_path)  # a relative socket path: AF_UNIX paths are capped near 104 bytes
    path, requests, servers = "wayland-t", [], []

    def serve(names=_GLOBALS, reject_opcode=None):
        server = socket.socket(socket.AF_UNIX)
        server.bind(path)
        server.listen(1)
        servers.append(server)

        def event(obj, opcode, body):
            return struct.pack("=II", obj, (len(body) + 8) << 16 | opcode) + body

        def run():
            client, _ = server.accept()
            buffer = b""
            while chunk := client.recv(65536):
                buffer += chunk
                while len(buffer) >= 8 and len(buffer) >= (size := struct.unpack_from("=II", buffer)[1] >> 16):
                    obj, word = struct.unpack_from("=II", buffer)
                    opcode, body, buffer = word & 0xFFFF, buffer[8:size], buffer[size:]
                    requests.append((obj, opcode, body))
                    if (obj, opcode) == (1, 1):
                        for number, name in enumerate(names, 1):
                            raw = name.encode() + b"\0"
                            padded = raw + b"\0" * (-len(raw) % 4)
                            client.sendall(event(2, 0, struct.pack("=II", number, len(raw)) + padded + struct.pack("=I", 2)))
                    elif (obj, opcode) == (1, 0):
                        client.sendall(event(struct.unpack("=I", body)[0], 0, b"\0" * 4))
                    elif obj > 2 and opcode == reject_opcode:
                        client.sendall(event(1, 0, struct.pack("=III", obj, 7, 4) + b"bad\0"))
            client.close()

        threading.Thread(target=run, daemon=True).start()
        return path, requests

    yield serve
    for server in servers:
        server.close()


def test_pointer_moves_relative_to_the_layout_origin(compositor):
    path, requests = compositor()
    with VirtualPointer(socket_path=path) as pointer:
        pointer.move(-1000, 20, (-1080, -1080, 3640, 3000))
        x, y, width, height = struct.unpack("=IIII", next(b for o, op, b in requests if op == 1 and len(b) == 20)[4:])
        assert (x, y, width, height) == (80, 1100, 3640, 3000)
        with pytest.raises(ValueError):
            pointer.move(5000, 20, (-1080, -1080, 3640, 3000))


def test_closing_releases_a_held_button(compositor):
    path, requests = compositor()
    pointer = VirtualPointer(socket_path=path)
    pointer.press()
    pointer.close()
    assert [struct.unpack("=III", b)[1:] for o, op, b in requests if op == 2 and len(b) == 12] == [(0x110, 1), (0x110, 0)]


def test_protocol_errors_and_missing_protocols_are_raised(compositor):
    path, _ = compositor(reject_opcode=2)
    with VirtualPointer(socket_path=path) as pointer, pytest.raises(WaylandError, match="bad"):
        pointer.click()


def test_compositor_without_virtual_pointer_is_reported(compositor):
    path, _ = compositor(names=("wl_seat",))
    with pytest.raises(WaylandError, match="does not offer"):
        VirtualPointer(socket_path=path)


@pytest.fixture
def backend(tmp_path, monkeypatch):
    built = WaylandBackend()
    built._env = {"XDG_RUNTIME_DIR": str(tmp_path)}
    monkeypatch.setattr(built, "_query", lambda what: {"monitors": _MONITORS}[what])
    return built


def test_layout_covers_rotated_monitors_and_negative_origins(backend):
    assert backend._layout() == (-1080, -1080, 3640, 3000)


def test_image_coordinates_map_back_through_the_capture_scale():
    view = _View(-1080, 0, 1080, 1920, 0.5)
    assert view.to_global(270, 480) == (-540, 960)
    with pytest.raises(ValueError):
        view.to_global(541, 0)


def test_stop_flag_refuses_captures_and_actions(backend, tmp_path):
    backend._pointer = backend._keyboard = object()  # touching either would raise AttributeError
    (tmp_path / _STOP_FLAG).touch()
    assert backend.type_text("hello").code == "stopped_by_user"
    with pytest.raises(RuntimeError, match="stopped"):
        backend.capture()


def test_a_locked_screen_refuses_captures_and_actions(backend, monkeypatch):
    monkeypatch.setattr(backend, "_query", lambda what: {"locked": {"locked": True}}[what])
    backend._pointer = backend._keyboard = object()  # touching either would raise AttributeError
    assert backend.type_text("hello").code == "screen_locked"
    with pytest.raises(RuntimeError, match="locked"):
        backend.capture()


def test_a_stop_key_the_user_already_bound_is_never_overridden(backend, monkeypatch):
    bind = {"modmask": 65, "key": "Escape", "submap": "", "arg": "their own command"}
    monkeypatch.setattr(backend, "_query", lambda what: [bind])
    monkeypatch.setattr(backend, "_run", lambda *argv: pytest.fail(f"ran {argv}"))
    with pytest.raises(RuntimeError, match="already bound"):
        backend._bind_stop_key()


# ── the SSH transport ───────────────────────────────────────────────────────
class _LocalShell(RemoteWaylandBackend):
    """The exact remote command, run by a local shell instead of ssh."""

    def _command(self):
        return ["sh", "-c", super()._command()[-1]]


def test_helper_boots_from_its_shipped_sources_and_reports_the_remote_error(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path))
    remote = _LocalShell("desk")
    with pytest.raises(RuntimeError, match="no running Hyprland session"):
        remote.start()
    remote.stop()


def test_a_lost_connection_is_reported_and_not_replayed():
    remote = RemoteWaylandBackend("desk")
    spawned = []

    def command():
        spawned.append(1)
        return ["sh", "-c", "read job; echo '{\"result\": \"ready\"}'; read request"]

    remote._command = command
    remote.start()
    with pytest.raises(ConnectionError, match="may or may not have happened"):
        remote.key("return")
    assert len(spawned) == 1


@pytest.mark.parametrize("host", ["-oProxyCommand=id", "desk; id", ""])
def test_host_cannot_smuggle_ssh_options_or_shell(host):
    with pytest.raises(ValueError):
        RemoteWaylandBackend(host)


# ── selection through the real tool entry point ─────────────────────────────
def test_configured_host_reaches_the_tool():
    config = {"computer_use": {"backend": "wayland", "wayland": {"host": "desk", "stop_key": "SUPER+F9"}}}
    with patch("hermes_cli.config.load_config_readonly", return_value=config):
        chosen = tool._new_backend("standard")
    assert type(chosen).__name__ == "RemoteWaylandBackend"
    assert (chosen._host, chosen._options["stop_key"]) == ("desk", "SUPER+F9")
    assert "'" not in json.dumps(chosen._command()[-1])[len("\"exec python3 -u -c '"):-2]
