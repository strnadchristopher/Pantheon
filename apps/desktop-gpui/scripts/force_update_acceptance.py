"""Settings \u2192 Updates: Force update asks first, waits for a release under way, and reports its threads.

`lane accept PARITY_FORCE_UPDATE_ONLY=1`. The fixture refuses the ordinary restart while work runs, its first
cutover fails and is rolled back, and the second succeeds.
"""
import os
import time
from unittest.mock import patch

from parity_driver import require


def exercise(parent, out):
    # Work that never ends, so the ordinary restart keeps waiting until Force update takes over.
    with patch.dict(os.environ, {"PARITY_BACKEND_BUSY": "1000"}), type(parent)(parent.runner) as window:
        window.ready()
        journey(window, out)


def journey(window, out):
    def shows(state):
        return window.wait(lambda f: f"update-backend-state-{state}" in f["anchors"], f"backend never showed {state}")

    def shot(name):
        time.sleep(0.6)
        window.png(out / f"force-update-{name}.png")

    window.wait(lambda f: "rail-updates" in f["anchors"] or "sidebar-update" in f["anchors"],
                "updater control did not paint")
    window.click("rail-updates" if "rail-updates" in window.read()["anchors"] else "sidebar-update")
    window.state(overlay="appearance", settingsTab=5)
    shows("ready")
    window.wait(lambda f: "force-update" in f["anchors"], "Force update is not offered")
    shot("ready")

    # Asking changes nothing, and Cancel takes it back.
    window.click("force-update")
    window.wait(lambda f: "force-update-confirm" in f["anchors"], "Force update did not ask first")
    shot("confirm")
    window.click("force-update-cancel")
    window.wait(lambda f: "force-update" in f["anchors"] and "force-update-confirm" not in f["anchors"],
                "Cancel did not close the question")
    shows("ready")

    # The ordinary restart waits for running work; Force update takes over from it.
    window.click("update-backend")
    shows("waiting")
    window.click("force-update")
    window.wait(lambda f: "force-update-go" in f["anchors"], "Force update did not ask first")
    window.click("force-update-go")
    shows("holding")
    shot("holding")
    shows("updating")
    shot("updating")
    shows("failed")
    window.wait(lambda f: "update-backend-active" in f["anchors"], "the rollback did not name its threads")
    shot("rolled-back")

    window.click("force-update")
    window.click("force-update-go")
    shows("up-to-date")
    window.wait(lambda f: "update-backend-active" in f["anchors"], "the result did not name its threads")
    window.wait(lambda f: "restart-backend" in f["anchors"], "Restart backend is not offered when up to date")
    # Two buttons never squeeze the line: it stays on one row, with them beside it or below.
    for size in ("narrow", "wide"):
        window.resize(size)
        anchors = window.read()["anchors"]
        line, control = (anchors[name]["rect"] for name in ("update-backend-state-up-to-date", "restart-backend"))
        require(
            line[3] - line[1] < 30 * 64 and (control[1] >= line[3] or control[0] >= line[2]), f"the line is squeezed at {size}: {line} {control}")
        shot(f"result-{size}")
    print("force update: asked, cancelled, took over a waiting restart, held, rolled back, updated", flush=True)
