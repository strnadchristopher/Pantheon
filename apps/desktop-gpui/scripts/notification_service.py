"""A freedesktop notification service for a private session bus: records what the app shows, and presses
its buttons when told. ``shown.json`` is what it was asked; ``press.json`` ({"number", "action"} or
{"number", "close": reason}) is done once. Like mako, a pressed notification then closes."""
import json
import sys
from pathlib import Path

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

NAME = "org.freedesktop.Notifications"


class Service(dbus.service.Object):
    def __init__(self, bus, folder):
        self.folder, self.notified, self.closed = folder, [], []
        super().__init__(bus, "/org/freedesktop/Notifications")
        self.save()
        GLib.timeout_add(50, self.press)

    def save(self):
        pending = self.folder / "shown.writing"
        pending.write_text(json.dumps({"notified": self.notified, "closed": self.closed}), encoding="utf-8")
        pending.replace(self.folder / "shown.json")

    def press(self):
        path = self.folder / "press.json"
        if path.exists():
            told = json.loads(path.read_text(encoding="utf-8"))
            path.unlink()
            if "action" in told:
                self.ActionInvoked(told["number"], told["action"])
            self.NotificationClosed(told["number"], told.get("close", 2))
        return True

    @dbus.service.method(NAME, out_signature="as")
    def GetCapabilities(self):
        return ["actions", "body", "body-markup"]

    @dbus.service.method(NAME, out_signature="ssss")
    def GetServerInformation(self):
        return "acceptance", "Pantheon", "1", "1.2"

    @dbus.service.method(NAME, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(self, app, replaces, icon, title, body, actions, hints, timeout):
        number = int(replaces) or len(self.notified) + 1
        self.notified.append({"number": number, "title": str(title), "body": str(body),
                              "actions": [str(item) for item in actions]})
        self.save()
        return number

    @dbus.service.method(NAME, in_signature="u")
    def CloseNotification(self, number):
        self.closed.append(int(number))
        self.save()
        self.NotificationClosed(number, 3)

    @dbus.service.signal(NAME, signature="uu")
    def NotificationClosed(self, number, reason):
        pass

    @dbus.service.signal(NAME, signature="us")
    def ActionInvoked(self, number, action):
        pass


if __name__ == "__main__":
    DBusGMainLoop(set_as_default=True)
    session = dbus.SessionBus()
    held = dbus.service.BusName(NAME, session, do_not_queue=True)
    service = Service(session, Path(sys.argv[1]))
    GLib.MainLoop().run()
