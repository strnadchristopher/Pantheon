"""A stalled `plugins.manage list` must not drop native plugins, raise the top banner, or stack
requests. Synthetic fixture and private display only; `PARITY_PLUGINS_INVENTORY_ONLY=1`."""
import json
import time

from parity_driver import eventually, require

CLIENT_TIMEOUT = 35  # workspace.rs default request timeout
POLL = 30  # native_inventory_sync::POLL


def journey(window, out, log):
    from shell_acceptance import QUOTA_CHIPS
    stats_path = log.with_name("plugins-list.json")
    gate = log.with_name("plugins-list-hold")

    def stats():
        try:
            return json.loads(stats_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return None

    def inventory(frame):
        return frame["state"]["nativeInventory"]

    window.resize("wide")
    frame = window.wait(lambda f: inventory(f)["loaded"] and not inventory(f)["inFlight"]
                        and all(n in f["anchors"] for n in QUOTA_CHIPS), "native plugins did not load")
    enabled = inventory(frame)["enabled"]
    require("quota" in enabled, f"quota is not live: {enabled}")
    require(frame["state"]["banner"] is None, f"banner before the stall: {frame['state']['banner']}")
    gate.write_text("hold", encoding="utf-8")

    # The next background refresh arrives on the slow cadence and is left unanswered.
    eventually(stats, lambda s: s["held"] >= 1, "no background refresh reached the stalled fixture",
               seconds=POLL + 10)
    window.wait(lambda f: inventory(f)["inFlight"], "client does not track the outstanding list")
    window.png(out / "plugins-inventory-in-flight.png")
    # Past the client timeout: the refresh fails, quietly.
    frame = eventually(window.read, lambda f: not inventory(f)["inFlight"],
                       "client never gave up on the stalled list", seconds=CLIENT_TIMEOUT + 10)
    time.sleep(1)
    frame = window.read()
    require(frame["state"]["banner"] is None, f"stalled refresh raised a banner: {frame['state']['banner']}")
    require(inventory(frame)["loaded"], "stalled refresh unloaded the inventory")
    require(inventory(frame)["enabled"] == enabled,
            f"native plugins changed after a stalled refresh: {inventory(frame)['enabled']} != {enabled}")
    missing = [n for n in QUOTA_CHIPS if n not in frame["anchors"]]
    require(not missing, f"native status chips vanished: {missing}")
    counted = stats()
    require(counted["held"] == 1 and counted["max_in_flight"] == 1,
            f"client stacked plugins.manage list requests: {counted}")
    window.png(out / "plugins-inventory-stalled.png")
    (out / "plugins-inventory.json").write_text(json.dumps({"stats": counted, "state": frame["state"]["nativeInventory"]},
                                                           indent=1), encoding="utf-8")
    # Answer the held list late (the client has already dropped it).
    gate.unlink()
