#!/usr/bin/env python3
"""Rendered screenshots of settings, Updates (with badge), Capabilities and the chats sidebar.

Runs under the Gamescope runner in place of shell_acceptance.journey. A fake release feed
and the synthetic fixture provide the app update, backend update and an available plugin.
"""
import json
import time

from parity_driver import require

SHOTS = ("ui-sidebar", "ui-settings", "ui-updates", "ui-updates-done", "ui-capabilities", "ui-capabilities-installing")


def journey(window, out):
    frame = window.wait(lambda f: f["state"]["boot"] in ("ready", "welcome"), "fixture not ready")
    if frame["state"]["boot"] == "welcome":
        window.ids.key("Escape")
    window.ready()
    window.wait(lambda f: any(n.startswith("stored:") for n in f["anchors"]), "no rows")
    # Badge: app update (feed) + backend update (fixture check) = 2.
    window.wait(lambda f: "updateBadge" in f["anchors"], "update badge did not paint")
    time.sleep(0.4)
    window.png(out / "ui-sidebar.png")

    window.click("rail-settings")
    window.state(overlay="appearance")
    time.sleep(0.3)
    window.png(out / "ui-settings.png")
    window.ids.key("Escape")
    window.ready()

    window.click("rail-updates")
    window.state(overlay="appearance", settingsTab=5)
    window.wait(lambda f: "update-backend" in f["anchors"] and "update-app" in f["anchors"], "update buttons")
    time.sleep(0.5)
    window.png(out / "ui-updates.png")
    # Double click must start one update only.
    window.click("update-backend")
    window.click("update-backend")
    time.sleep(1.0)
    window.png(out / "ui-updates-running.png")
    time.sleep(7)
    window.png(out / "ui-updates-done.png")
    window.ids.key("Escape")
    window.ready()

    window.click("nav-capabilities")
    window.wait(lambda f: "install-plugin" in f["anchors"], "available plugin did not appear")
    time.sleep(0.3)
    window.png(out / "ui-capabilities.png")
    window.click("install-plugin")
    window.click("install-plugin")
    time.sleep(1.0)
    window.png(out / "ui-capabilities-installing.png")
    (out / "ui-final.json").write_text(json.dumps(window.read()), encoding="utf-8")
