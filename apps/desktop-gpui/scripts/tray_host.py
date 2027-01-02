"""A tray host for a private session bus: owns the StatusNotifierWatcher name, as Waybar does, and
writes the items it is given to ``items.json``."""
import json
import sys
from pathlib import Path

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

NAME = "org.kde.StatusNotifierWatcher"


class Watcher(dbus.service.Object):
    def __init__(self, bus, path):
        self.path, self.items = path, []
        super().__init__(bus, "/StatusNotifierWatcher")

    @dbus.service.method(NAME, in_signature="s", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, service, sender):
        self.items.append([sender, str(service)] if service.startswith("/") else [str(service), "/StatusNotifierItem"])
        pending = self.path.with_suffix(".writing")
        pending.write_text(json.dumps(self.items), encoding="utf-8")
        pending.replace(self.path)


if __name__ == "__main__":
    DBusGMainLoop(set_as_default=True)
    session = dbus.SessionBus()
    watcher = Watcher(session, Path(sys.argv[1]))
    held = dbus.service.BusName(NAME, session, do_not_queue=True)
    GLib.MainLoop().run()
