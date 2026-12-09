#!/usr/bin/env python3
"""Minimal StatusNotifierWatcher on the runner's private D-Bus session."""
import ctypes as c
import json
import os
import sys
from pathlib import Path

P, S, U = c.c_void_p, c.c_char_p, c.c_uint
CALL = c.CFUNCTYPE(None, P, S, S, S, S, P, P, P)
GET = c.CFUNCTYPE(P, P, S, S, S, S, P, P)

XML = b"""<node><interface name="org.kde.StatusNotifierWatcher">
<method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
<method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
<property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
<property name="RegisteredStatusNotifierItems" type="as" access="read"/>
<property name="ProtocolVersion" type="i" access="read"/>
</interface></node>"""
NAME = b"org.kde.StatusNotifierWatcher"


class VTable(c.Structure):
    _fields_ = [("call", CALL), ("get", GET), ("set", P), ("padding", P * 8)]


def symbol(library, name, result, *arguments):
    function = getattr(library, name)
    function.restype = result
    function.argtypes = arguments
    return function


def main():
    out = Path(sys.argv[1]).resolve()
    private = Path(os.environ["PARITY_PRIVATE"]).resolve()
    if private not in out.parents or not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        raise ValueError("Tray watcher requires the private runner")
    gio = c.CDLL("libgio-2.0.so.0")
    glib = c.CDLL("libglib-2.0.so.0")
    bus_get = symbol(gio, "g_bus_get_sync", P, c.c_int, P, P)
    info_new = symbol(gio, "g_dbus_node_info_new_for_xml", P, S, P)
    lookup = symbol(gio, "g_dbus_node_info_lookup_interface", P, P, S)
    register = symbol(gio, "g_dbus_connection_register_object", U, P, S, P, c.POINTER(VTable), P, P, P)
    own_name = symbol(gio, "g_bus_own_name_on_connection", U, P, S, U, P, P, P, P)
    reply = symbol(gio, "g_dbus_method_invocation_return_value", None, P, P)
    variant_child = symbol(glib, "g_variant_get_child_value", P, P, c.c_size_t)
    variant_string = symbol(glib, "g_variant_get_string", S, P, P)
    variant_unref = symbol(glib, "g_variant_unref", None, P)
    new_bool = symbol(glib, "g_variant_new_boolean", P, c.c_int)
    new_int = symbol(glib, "g_variant_new_int32", P, c.c_int32)
    new_list = symbol(glib, "g_variant_new_strv", P, c.POINTER(S), c.c_ssize_t)
    loop_new = symbol(glib, "g_main_loop_new", P, P, c.c_int)
    loop_run = symbol(glib, "g_main_loop_run", None, P)
    items = []

    @CALL
    def invoke(_bus, sender, _path, _interface, method, args, invocation, _data):
        if method == b"RegisterStatusNotifierItem":
            child = variant_child(args, 0)
            item = variant_string(child, None)
            variant_unref(child)
            destination, object_path = (sender, item) if item.startswith(b"/") else (item, b"/StatusNotifierItem")
            address = {"destination": destination.decode(), "path": object_path.decode()}
            if address not in items:
                items.append(address)
                stage = out.with_suffix(".tmp")
                stage.write_text(json.dumps(items), encoding="utf-8")
                stage.replace(out)
        reply(invocation, None)

    @GET
    def get(_bus, _sender, _path, _interface, prop, _error, _data):
        if prop == b"IsStatusNotifierHostRegistered":
            return new_bool(1)
        if prop == b"ProtocolVersion":
            return new_int(0)
        values = [(item["destination"] + item["path"]).encode() for item in items]
        return new_list((S * len(values))(*values), len(values))

    bus = bus_get(2, None, None)
    info = info_new(XML, None)
    table = VTable(invoke, get)
    if not bus or not info or not register(bus, b"/StatusNotifierWatcher", lookup(info, NAME), c.byref(table), None, None, None):
        raise RuntimeError("Unable to register StatusNotifierWatcher")
    if not own_name(bus, NAME, 0, None, None, None, None):
        raise RuntimeError("Unable to reserve StatusNotifierWatcher name")
    loop_run(loop_new(None, 0))


if __name__ == "__main__":
    main()
