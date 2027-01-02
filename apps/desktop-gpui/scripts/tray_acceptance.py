"""The Linux tray icon (`PARITY_TRAY_ONLY=1`): the app as installed, with no flag, on a private session
bus. The bar starts after the app and restarts; the icon is there both times. Clicking it asks the window
manager, or Hyprland, to focus the window; its menu is the macOS and Windows one; and closing the window
still ends the app.
"""
import ctypes
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
from contextlib import contextmanager
from pathlib import Path
from unittest import mock

import dbus

from parity_driver import Window, XEvent, eventually, require

ITEM, MENU = "org.kde.StatusNotifierItem", "com.canonical.dbusmenu"


@contextmanager
def bar():
    """A bar with a tray, and the one item it was given."""
    items = Path(tempfile.mkdtemp(prefix="tray-")) / "items.json"
    running = subprocess.Popen([sys.executable, str(Path(__file__).with_name("tray_host.py")), str(items)])
    try:
        eventually(items.exists, bool, "Pantheon did not register a tray icon")
        given = json.loads(items.read_text(encoding="utf-8"))
        require(len(given) == 1, f"the bar was given more than one icon: {given}")
        yield dbus.SessionBus().get_object(*given[0], introspect=False)
    finally:
        running.terminate()
        running.wait(timeout=5)


def menu_of(item):
    path = item.Get(ITEM, "Menu", dbus_interface=dbus.PROPERTIES_IFACE)
    menu = dbus.Interface(dbus.SessionBus().get_object(item.bus_name, path, introspect=False), MENU)
    _, (_, _, children) = menu.GetLayout(0, -1, dbus.Array([], "s"))
    return menu, {str(own["label"]): number for number, own, _ in children}


def pick(item, label):
    menu, entries = menu_of(item)
    menu.Event(entries[label], "clicked", dbus.Int32(0, variant_level=1), dbus.UInt32(0))


def check_item(item):
    shown = item.GetAll(ITEM, dbus_interface=dbus.PROPERTIES_IFACE)
    require((shown["Id"], shown["Title"], shown["Status"]) == ("ai.nous.hermes.gpui", "Pantheon", "Active"),
            f"the tray item names itself wrong: {shown['Id']}, {shown['Title']}, {shown['Status']}")
    for width, height, argb in shown["IconPixmap"]:
        require(len(argb) == width * height * 4, f"the {width}px icon has {len(argb)} bytes")
        ink = [sum(argb[at + 1:at + 4]) / 3 for at in range(0, len(argb), 4) if argb[at] > 200]
        require(len(ink) > width * height / 2 and max(ink) - min(ink) > 150, f"the {width}px icon is not legible")
    require(list(menu_of(item)[1]) == ["Show Pantheon", "Notifications", "Quit Pantheon"], "the tray menu is wrong")


def activation_asked(window):
    """Whether the window manager was asked to bring this window forward. Gamescope keeps the focus where
    it likes, so the request is what the app answers for."""
    ids, event, asked = window.ids, XEvent(), False
    wanted = ids.lib.XInternAtom(ids.display, b"_NET_ACTIVE_WINDOW", 0)
    root = ids.lib.XDefaultRootWindow(ids.display)
    while ids.lib.XCheckTypedEvent(ids.display, 33, ctypes.byref(event)):
        asked |= (event.client.window, event.client.message_type) == (window.window, wanted)
    ids.lib.XSelectInput(ids.display, root, 1 << 19)  # SubstructureNotify
    ids.lib.XSync(ids.display, 0)
    return asked


@contextmanager
def hyprland():
    """Hyprland's request socket under a classic configuration: it knows `focuswindow`, not Lua."""
    # no-tmp: ok — AF_UNIX's 108-byte path limit rules out the run's own deep scratch folder.
    with tempfile.TemporaryDirectory(dir="/tmp") as runtime, socket.socket(socket.AF_UNIX) as server:
        folder = Path(runtime) / "hypr/test"
        folder.mkdir(parents=True)
        for entry in Path(os.environ["XDG_RUNTIME_DIR"]).iterdir():  # Gamescope's own sockets
            (Path(runtime) / entry.name).symlink_to(entry)
        server.bind(str(folder / ".socket.sock"))
        server.listen()
        asked = []

        def answer():
            while True:
                try:
                    peer, _ = server.accept()
                except OSError:
                    return
                with peer:
                    asked.append(peer.recv(4096).decode())
                    peer.sendall(b"ok" if asked[-1].startswith("dispatch focuswindow") else b"Invalid dispatcher")

        threading.Thread(target=answer, daemon=True).start()
        with mock.patch.dict(os.environ, XDG_RUNTIME_DIR=runtime, HYPRLAND_INSTANCE_SIGNATURE="test"):
            yield asked
        server.shutdown(socket.SHUT_RDWR)


def journey(window, out, log):
    lib = window.ids.lib
    lib.XSelectInput.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_long]
    lib.XCheckTypedEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(XEvent)]
    with bar() as item:
        check_item(item)
    with bar() as item:  # the bar restarted
        check_item(item)
        require(not activation_asked(window), "the window asked to come forward before the click")
        item.Activate(0, 0, dbus_interface=ITEM)
        eventually(lambda: activation_asked(window), bool, "clicking the icon did not bring Pantheon forward")
        pick(item, "Notifications")
        window.state(overlay="tray")
        window.png(out / "tray-notifications.png")
        window.ids.key("Escape")
        window.state(overlay=None)
        window.ids.request_close(window.window)
        # Ended, not hidden. Its exit code says nothing: GPUI 0.2.2 panics in its X11 client on the way out.
        eventually(window.proc.poll, lambda code: True, "closing the window did not end the app")
        eventually(lambda: dbus.SessionBus().name_has_owner(item.bus_name), lambda there: not there,
                   "the closed app is still on the bus")
    with hyprland() as asked, Window(window.runner) as second, bar() as item:
        second.ready()
        item.Activate(0, 0, dbus_interface=ITEM)
        eventually(lambda: asked[-1:] == [f"dispatch focuswindow pid:{second.proc.pid}"], bool,
                   f"clicking the icon did not ask Hyprland for the window: {asked}")
        pick(item, "Quit Pantheon")
        require(second.proc.wait(timeout=10) == 0, "Quit Pantheon did not end the app")
