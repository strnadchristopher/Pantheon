"""Settings → Updates through one synthetic backend update: ready, updating, failed, up to date.

`archie.sh accept PARITY_UPDATER_ONLY=1`. The fixture's first cutover fails and is rolled
back; the retry succeeds.
"""
import time


def shot(window, out, state, name):
    window.wait(lambda f: f"update-backend-state-{state}" in f["anchors"], f"backend never showed {state}")
    time.sleep(0.4)
    window.png(out / f"updater-{name}.png")


def journey(window, out):
    window.wait(lambda f: "rail-updates" in f["anchors"] or "sidebar-update" in f["anchors"],
                "updater control did not paint")
    window.click("rail-updates" if "rail-updates" in window.read()["anchors"] else "sidebar-update")
    window.state(overlay="appearance", settingsTab=5)
    window.wait(lambda f: "update-app-state-up-to-date" in f["anchors"], "app status did not paint")
    shot(window, out, "ready", "ready")
    # A double click starts one cutover.
    window.click("update-backend")
    window.click("update-backend")
    shot(window, out, "updating", "updating")
    window.wait(lambda f: "update-backend-details" in f["anchors"], "failure details toggle did not paint")
    window.click("update-backend-details")
    shot(window, out, "failed", "failed")
    window.click("update-backend")
    window.wait(lambda f: "update-backend-state-updating" in f["anchors"], "retry did not start")
    shot(window, out, "up-to-date", "up-to-date")
    print("updater states: ready, updating, failed, up to date", flush=True)
