#!/usr/bin/env python3
"""X11 StatusNotifierItem sidecar. The only window it can map is the GPUI parent's."""
import ctypes as c
import ctypes.util
import json
import os
from pathlib import Path
import select
import sys
import time

sys.dont_write_bytecode = True
from parity_driver import X11, command, eventually

WATCHER = b"org.kde.StatusNotifierWatcher"
WATCH_PATH = b"/StatusNotifierWatcher"
ITEM = b"org.kde.StatusNotifierItem"
ITEM_PATH = b"/StatusNotifierItem"
PROPERTIES = b"org.freedesktop.DBus.Properties"

ITEM_XML = b"""<node><interface name="org.kde.StatusNotifierItem">
 <method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
 <property name="Category" type="s" access="read"/>
 <property name="Id" type="s" access="read"/>
 <property name="Title" type="s" access="read"/>
 <property name="Status" type="s" access="read"/>
 <property name="IconName" type="s" access="read"/>
 <property name="IconPixmap" type="a(iiay)" access="read"/>
 <property name="ItemIsMenu" type="b" access="read"/>
</interface></node>"""

P, U, I, S = c.c_void_p, c.c_uint, c.c_int, c.c_char_p
METHOD = c.CFUNCTYPE(None, P, S, S, S, S, P, P, P)
GET = c.CFUNCTYPE(P, P, S, S, S, S, P, P)


def load(name, methods):
    file = ctypes.util.find_library(name)
    if file is None:
        raise RuntimeError(f"{name} library unavailable")
    library = c.CDLL(file)
    for key, result, args in methods:
        function = getattr(library, key)
        function.argtypes = args
        function.restype = result
    return library


class VTable(c.Structure):
    _fields_ = [("method", METHOD), ("get_property", GET), ("set_property", P),
                ("padding", P * 8)]


class Bus:
    def __init__(self):
        self.gio = load("gio-2.0", [
            ("g_bus_get_sync", P, [I, P, P]),
            ("g_dbus_connection_get_unique_name", S, [P]),
            ("g_dbus_node_info_new_for_xml", P, [S, P]),
            ("g_dbus_node_info_lookup_interface", P, [P, S]),
            ("g_dbus_connection_register_object", U, [P, S, P, c.POINTER(VTable), P, P, P]),
            ("g_dbus_connection_call_sync", P, [P, S, S, S, S, P, P, I, I, P, P]),
            ("g_dbus_method_invocation_return_value", None, [P, P]),
        ])
        self.glib = load("glib-2.0", [
            ("g_main_context_iteration", I, [P, I]),
            ("g_variant_new_string", P, [S]),
            ("g_variant_new_boolean", P, [I]),
            ("g_variant_parse", P, [P, S, P, P, P]),
            ("g_variant_new_uint32", P, [U]),
            ("g_variant_get_uint32", U, [P]),
            ("g_variant_new_tuple", P, [c.POINTER(P), c.c_size_t]),
            ("g_variant_get_child_value", P, [P, c.c_size_t]),
            ("g_variant_get_variant", P, [P]),
            ("g_variant_get_boolean", I, [P]),
            ("g_variant_get_string", S, [P, P]),
            ("g_variant_unref", None, [P]),
        ])
        self.connection = self.gio.g_bus_get_sync(2, None, None)
        if not self.connection:
            raise RuntimeError("session bus unavailable")

    def export(self, path, xml, interface, method, read_property):
        self.table = VTable(METHOD(method), GET(read_property), None)
        self.node = self.gio.g_dbus_node_info_new_for_xml(xml, None)
        interface = self.gio.g_dbus_node_info_lookup_interface(self.node, interface)
        if not self.gio.g_dbus_connection_register_object(
                self.connection, path, interface, c.byref(self.table), None, None, None):
            raise RuntimeError("could not export tray object")

    def call(self, name, path, interface, method, *args):
        parsed = [self.glib.g_variant_new_string(arg) if isinstance(arg, bytes) else arg for arg in args]
        params = self.glib.g_variant_new_tuple((P * len(parsed))(*parsed), len(parsed))
        return self.gio.g_dbus_connection_call_sync(
            self.connection, name, path, interface, method, params, None, 0, 600, None, None)

    def discard(self, value):
        if value:
            self.glib.g_variant_unref(value)

    def watcher(self):
        reply = self.call(b"org.freedesktop.DBus", b"/org/freedesktop/DBus",
                          b"org.freedesktop.DBus", b"GetNameOwner", WATCHER)
        if not reply:
            return None
        child = self.glib.g_variant_get_child_value(reply, 0)
        owner = self.glib.g_variant_get_string(child, None)
        self.discard(child)
        self.discard(reply)
        return owner

    def host_ready(self, owner):
        reply = self.call(owner, WATCH_PATH, PROPERTIES, b"Get",
                          WATCHER, b"IsStatusNotifierHostRegistered")
        if not reply:
            return False
        wrapper = self.glib.g_variant_get_child_value(reply, 0)
        value = self.glib.g_variant_get_variant(wrapper)
        ready = bool(self.glib.g_variant_get_boolean(value))
        for item in (value, wrapper, reply):
            self.discard(item)
        return ready

    def iterate(self):
        while self.glib.g_main_context_iteration(None, False):
            pass


def find_owned_window(x11, pid):
    import re
    for line in command("xwininfo", "-root", "-tree").splitlines():
        if not re.search(r'"Pantheon(?: · Synthetic fixture)?"', line):
            continue
        match = re.search(r"(0x[\da-f]+)", line)
        if match and re.search(rf"=\s*{pid}\s*$", command("xprop", "-id", match[1], "_NET_WM_PID")):
            return int(match[1], 16)
    return None


class Tray:
    def __init__(self, parent, icon):
        self.x11 = X11()
        self.window = eventually(lambda: find_owned_window(self.x11, parent), bool, "GPUI window missing")
        self.pid = parent
        pixels = bytes.fromhex(icon)
        if len(pixels) != 24 * 24 * 4:
            raise ValueError("expected 24×24 ARGB tray pixels")
        values = ", ".join(str(pixel) for pixel in pixels)
        self.icon = f"[(24, 24, [byte {values}])]".encode()
        for fn in ("XMapRaised", "XUnmapWindow"):
            getattr(self.x11.lib, fn).argtypes = [P, c.c_ulong]
        self.hidden = False
        self.bus = Bus()
        self.owner = None
        self.bus.export(ITEM_PATH, ITEM_XML, ITEM, self.method, self.read_property)

    def hide(self):
        if self.owner and find_owned_window(self.x11, self.pid) == self.window:
            self.x11.lib.XUnmapWindow(self.x11.display, self.window)
            self.x11.lib.XSync(self.x11.display, False)
            self.hidden = True
            print("HIDDEN", flush=True)

    def show(self):
        if find_owned_window(self.x11, self.pid) == self.window:
            self.x11.lib.XMapRaised(self.x11.display, self.window)
            self.x11.lib.XSync(self.x11.display, False)
            # A window manager can redirect the map request and apply it later.
            # Focusing an unmapped X11 window raises BadMatch.
            eventually(lambda: self.x11.mapped(self.window), bool,
                       "tray window did not remap", seconds=2)
            self.x11.lib.XSetInputFocus(self.x11.display, self.window, 2, 0)
            self.x11.lib.XSync(self.x11.display, False)
        if self.hidden:
            print("SHOWN", flush=True)
        self.hidden = False

    def method(self, _connection, _sender, _path, _interface, name, _parameters, invocation, _user):
        try:
            if name == b"Activate":
                self.show()
        except (OSError, RuntimeError):
            pass
        finally:
            self.bus.gio.g_dbus_method_invocation_return_value(invocation, None)

    def read_property(self, _connection, _sender, _path, _interface, name, _error, _user):
        if name == b"ItemIsMenu":
            return self.bus.glib.g_variant_new_boolean(False)
        if name == b"IconPixmap":
            return self.bus.glib.g_variant_parse(None, self.icon, None, None, None)
        value = {b"Category": b"ApplicationStatus", b"Id": b"hermes-desktop-gpui",
                 b"Title": b"Pantheon", b"Status": b"Active", b"IconName": b""}.get(name)
        return self.bus.glib.g_variant_new_string(value) if value is not None else None

    def register(self):
        owner = self.bus.watcher()
        if owner == self.owner and owner and self.bus.host_ready(owner):
            return
        if self.owner:
            self.owner = None
            if self.hidden:
                self.show()
            print("LOST", flush=True)
        if owner and self.bus.host_ready(owner):
            # A path argument binds the registration to this exporting connection's unique name.
            reply = self.bus.call(owner, WATCH_PATH, WATCHER, b"RegisterStatusNotifierItem", ITEM_PATH)
            if reply:
                self.bus.discard(reply)
                self.owner = owner
                print("READY", flush=True)

    def run(self):
        due = 0
        try:
            while os.getppid() == self.pid:
                self.bus.iterate()
                now = time.monotonic()
                if now >= due:
                    self.register()
                    due = now + 0.75
                if select.select([sys.stdin], [], [], 0.05)[0]:
                    cmd = sys.stdin.readline()
                    if not cmd:
                        break
                    if cmd == "HIDE\n":
                        self.hide()
                    if cmd == "SHOW\n":
                        self.show()
        finally:
            if self.hidden and os.getppid() == self.pid:
                self.show()
            self.x11.close()


WATCH_XML = b"""<node><interface name="org.kde.StatusNotifierWatcher">
 <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
 <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
</interface></node>"""


def watch_fixture(output):
    if not os.environ.get("PARITY_PRIVATE") or not Path(output).resolve().is_relative_to(
            Path(os.environ["PARITY_PRIVATE"]).resolve()):
        raise SystemExit("fixture watcher requires runner-private output")
    bus = Bus()
    # DO_NOT_QUEUE preserves another watcher already running on this bus.
    reply = bus.call(b"org.freedesktop.DBus", b"/org/freedesktop/DBus", b"org.freedesktop.DBus",
                     b"RequestName", WATCHER, bus.glib.g_variant_new_uint32(4))
    if not reply:
        raise SystemExit("could not request fixture watcher name")
    child = bus.glib.g_variant_get_child_value(reply, 0)
    result = bus.glib.g_variant_get_uint32(child)
    bus.discard(child)
    bus.discard(reply)
    if result != 1:
        raise SystemExit("the runner bus already has a watcher")

    def registered(_connection, sender, _path, _interface, _name, params, invocation, _user):
        arg = bus.glib.g_variant_get_child_value(params, 0)
        path = bus.glib.g_variant_get_string(arg, None)
        bus.discard(arg)
        try:
            if path == ITEM_PATH:
                target = Path(output)
                temp = target.with_suffix(".next")
                temp.write_text(json.dumps({"destination": sender.decode(), "path": path.decode()}))
                temp.replace(target)
        finally:
            bus.gio.g_dbus_method_invocation_return_value(invocation, None)

    bus.export(WATCH_PATH, WATCH_XML, WATCHER, registered,
               lambda *_: bus.glib.g_variant_new_boolean(True))
    print("READY", flush=True)
    while not select.select([sys.stdin], [], [], 0.02)[0]:
        bus.iterate()


def main():
    if sys.argv[1] == "--fixture-watcher":
        watch_fixture(sys.argv[2])
        return
    if sys.argv[1] == "--restore":
        parent = int(sys.argv[2])
        if parent != os.getppid():
            raise SystemExit("tray restore requires the GPUI parent")
        x11 = X11()
        window = find_owned_window(x11, parent)
        if window:
            x11.lib.XMapRaised.argtypes = [P, c.c_ulong]
            x11.lib.XMapRaised(x11.display, window)
            x11.lib.XSync(x11.display, False)
        x11.close()
        return
    parent, icon = int(sys.argv[1]), sys.argv[2]
    if parent != os.getppid():
        raise SystemExit("tray helper requires the GPUI parent")
    Tray(parent, icon).run()


if __name__ == "__main__":
    main()
