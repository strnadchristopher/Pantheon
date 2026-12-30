"""The real-pair journey's Fleet step: the page over the real scheduler, with made-up computers reporting to it.

Only the helpers' hub is a stand-in. The queue, the states, their reasons and the pause are the gateway's own.
``fleet.json`` in the control directory holds what the computers report: ``{"hosts": {name: changes}}``. With
``"refuse"`` a press fails, and with ``"absent"`` the gateway starts without the fleet methods, as an older one.
"""
from importlib import import_module
import json
import os
import subprocess
import sys
import time

GB = 1024 ** 3
PLATFORMS = {"archie": "linux", "sonnet": "darwin", "haiku": "linux", "noah": "linux"}


def _report(name, changes):
    metrics = {"at": time.time(), "load1": 2.4, "cpus": 12, "ram_total": 64 * GB, "ram_free": 40 * GB,
               "disk_free": 310 * GB, "person": {"active": False, "locked": False}, **changes.get("metrics", {})}
    return {"name": name, "connected": changes.get("connected", True), "platform": PLATFORMS[name],
            "features": changes.get("features", []), "metrics": metrics}


class Hub:
    """What the scheduler asks the helpers' hub."""

    def __init__(self, said):
        self.said = said

    def hosts(self):
        return [_report(name, changes) for name, changes in self.said["hosts"].items()]

    def jobs(self, open_only=True):
        return []

    def abandon(self, job):
        pass

    pause = resume = abandon


def install(control):
    """In the backend, before the gateway starts. Without ``fleet.json`` nothing changes."""
    said = control("fleet.json", None)
    if not said:
        return
    from gateway import compute_rpc
    if said.get("absent"):
        compute_rpc.handlers = lambda connection: {}
        return
    fleet, machines, placement = (import_module(f"plugins.compute-scheduler.{name}")
                                  for name in ("fleet", "machines", "placement"))
    placement.fleet = lambda: Hub(control("fleet.json", said))
    machines.here = lambda: machines.Report.model_validate(_report("noah", {}))
    press = fleet.control

    def control_host(*args):
        if control("fleet.json", said).get("refuse"):
            raise OSError("the real-pair run refuses this press")
        return press(*args)

    fleet.control = control_host


def seed(said, steps):
    """Put work in the queue as the gateway's own callers do."""
    placement, store = (import_module(f"plugins.compute-scheduler.{name}") for name in ("placement", "store"))
    machines = import_module("plugins.compute-scheduler.machines")
    machines.here = lambda: machines.Report.model_validate(_report("noah", {}))
    hub = Hub(said)
    for verb, value in steps:
        if verb == "ask":
            if placement.request(value, client=hub).state == "reserved":
                placement.started(value["id"])
        elif verb == "end":
            placement.release(value, client=hub)
        elif verb == "word":
            with store.opened() as db:
                store.set_override(db, value.pop("host"), time.time(), **value)


def fleet(j, check, pair):
    w, b, soft_wait, shot = j.window, j.backend, pair.soft_wait, pair.shot
    said = {"hosts": {"archie": {"metrics": {"load1": 4.2, "gpu": {"busy_percent": 12, "held": False}}},
                      "sonnet": {"metrics": {"cpus": 8, "ram_total": 16 * GB, "ram_free": 7 * GB}},
                      "haiku": {"features": ["field"], "metrics": {"load1": 0.6, "cpus": 8, "ram_total": 16 * GB,
                                                                   "ram_free": 11 * GB, "disk_free": 64 * GB}}}}

    def report(**changes):
        said.update(changes)
        b.set_control("fleet.json", said)

    def queue(*steps):
        env = {**os.environ, "PYTHONPATH": os.environ["REAL_PAIR_TREE"]}
        subprocess.run([os.environ["REAL_PAIR_PYTHON"], "-B", __file__], input=json.dumps([said, steps]), text=True,
                       env=env, cwd=os.environ["REAL_PAIR_TREE"], check=True, timeout=60)

    def host(name):
        return next(h for h in pair.gw("compute.fleet")["hosts"] if h["name"] == name)

    def becomes(name, state, seconds=10):
        """The gateway's own word for a computer, once its answer is in."""
        until = time.monotonic() + seconds
        while (found := host(name))["state"] != state and time.monotonic() < until:
            time.sleep(0.2)
        return found

    def reads(host_name, state, seconds=15):
        return soft_wait(w, lambda f: f"fleet-{host_name}-{state}" in f["anchors"], seconds) is not None

    def shown():
        return sorted(name for name in w.read()["anchors"] if "fleet" in name)

    def asked(since):
        """The fleet reads this client sent after *since*."""
        logs = (j.runner.private / "client-a").glob("wire-*.jsonl")
        sent = [json.loads(line) for log in logs for line in log.read_text().splitlines()]
        return sum(entry["method"] == "compute.fleet" and entry["at"] >= since for entry in sent)

    def restart_backend():
        b.stop()
        b.start()
        pair.wait(w, lambda f: f["state"]["boot"] == "ready", "the client did not reconnect", 90)

    report()
    restart_backend()
    pair.new_chat(w)
    chat = pair.send(w, "Draw the tide chart")
    queue(("word", {"host": "archie", "available": True, "until": None, "who": "the user", "words": "free tonight"}),
          ("ask", {"id": "tide", "kind": "lane", "title": "Build the tide chart app", "owner": chat, "needs": {"gpu": True}}),
          ("ask", {"id": "guide", "kind": "agent", "title": "Write the harbour guide", "needs": {"os": "macos"}}),
          ("ask", {"id": "buoy", "kind": "job", "title": "Test the buoy sensor", "needs": {"features": ["field"]}}))

    w.click("sidebar-fleet")
    check("normal: all four computers read Open", all(reads(name, "open") for name in PLATFORMS), shown())
    check("normal: the work is on the page", "fleet-work-tide" in w.read()["anchors"], shown())
    shot(w, j.out, "fleet-normal")

    w.click("fleet-archie-pause")
    check("pause: it reads Paused", reads("archie", "paused"), shown())
    state = becomes("archie", "paused")
    check("pause: the gateway holds it", (state["state"], (state["paused"] or {}).get("who")) == ("paused", "the user"), state)
    check("pause: what runs there goes on", [work["id"] for work in state["work"]] == ["tide"], state)
    time.sleep(6)  # past the next read
    check("pause: the next read agrees, and Resume is offered",
          reads("archie", "paused", 1) and "fleet-archie-resume" in w.read()["anchors"], shown())
    shot(w, j.out, "fleet-paused")
    w.click("fleet-archie-resume")
    check("resume: it reads Open", reads("archie", "open"), shown())
    state = becomes("archie", "open")
    check("resume: the gateway let go", (state["state"], state["paused"]) == ("open", None), state)

    report(refuse=True)
    w.click("fleet-sonnet-pause")
    check("a refused press says so and goes back", reads("sonnet", "refused") and reads("sonnet", "open", 1), shown())
    shot(w, j.out, "fleet-refused")
    report(refuse=False)
    w.click("fleet-sonnet-pause")
    check("pressed again, it takes", reads("sonnet", "paused") and "fleet-sonnet-refused" not in w.read()["anchors"], shown())
    w.click("fleet-sonnet-resume")
    reads("sonnet", "open")

    said["hosts"]["haiku"]["connected"] = False
    report()
    check("down: a computer that went away reads Down", reads("haiku", "down", 25), shown())
    shot(w, j.out, "fleet-down")

    queue(("end", "tide"),
          ("ask", {"id": "bench", "kind": "job", "title": "Lighthouse benchmark", "needs": {"gpu": True, "os": "linux"},
                   "exclusive_seconds": 5400}),
          ("ask", {"id": "film", "kind": "agent", "title": "Render the lighthouse film", "owner": chat,
                   "needs": {"gpu": True, "os": "linux"}}))
    said["hosts"]["sonnet"]["metrics"]["person"] = {"active": True, "locked": False}
    report()
    check("waiting: the item is listed", soft_wait(w, lambda f: "fleet-waiting-0" in f["anchors"], 15) is not None, shown())
    check("held and in use read as themselves", reads("archie", "held") and reads("sonnet", "in-use"), shown())
    why = pair.gw("compute.fleet")["waiting"][0]["hosts"]
    check("waiting: every computer gives its reason", set(why) == set(PLATFORMS), why)
    shot(w, j.out, "fleet-waiting")

    queue(("end", "film"), ("end", "bench"),
          ("word", {"host": "archie", "available": False, "until": None, "who": "the user", "words": "editing tonight"}))
    said["hosts"]["sonnet"]["metrics"].update(person={"active": False, "locked": False}, disk_free=6 * GB)
    report()
    check("closed and full read as themselves", reads("archie", "closed") and reads("sonnet", "full"), shown())
    shot(w, j.out, "fleet-closed-full")

    since = time.time()
    time.sleep(12)
    check("open: it asks about every five seconds", 2 <= asked(since) <= 3, asked(since))
    w.click("sidebar-artifacts")
    time.sleep(1)
    since = time.time()
    time.sleep(12)
    check("closed: it does not ask at all", asked(since) == 0, asked(since))

    w.click("sidebar-fleet")
    reads("archie", "closed")
    report(absent=True)
    restart_backend()
    check("a gateway without the fleet: the page closes and its entry goes",
          soft_wait(w, lambda f: not any("fleet" in name for name in f["anchors"]), 20) is not None, shown())
    shot(w, j.out, "fleet-absent")
    b.set_control("fleet.json", None)
    restart_backend()


if __name__ == "__main__":
    seed(*json.load(sys.stdin))
