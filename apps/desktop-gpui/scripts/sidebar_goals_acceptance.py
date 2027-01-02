"""Threads of one goal sit under it in In Progress, and only a change of state moves a row."""
import time

from parity_driver import apply_rect, require
from sidebar_groups_acceptance import group_of, looks

COAST, PLANTING = "Coast walk release", "Spring planting"


def order_of(frame):
    names = [name for name in frame["anchors"] if name.startswith("stored:goal-")]
    return [name.removeprefix("stored:goal-") for name in sorted(names, key=lambda n: apply_rect(frame["anchors"][n])[1])]


def ask(window, log, name):
    """Have the fixture act, and wait until it has."""
    flag = log.with_name(name)
    flag.touch()
    window.wait(lambda _: not flag.exists(), f"the fixture did not take {name}")


def journey(window, out, log):
    window.wait(lambda f: len(order_of(f)) == 8, "the staged threads are not listed")
    looks(window, out, "goals")
    frame = window.read()
    require(order_of(frame) == ["store", "bread", "photos", "tiles", "beds", "seeds", "hut", "compost"],
            f"wrong order: {order_of(frame)}")
    for sid, group in (("store", "Needs You"), ("tiles", COAST), ("photos", COAST), ("seeds", PLANTING), ("beds", PLANTING)):
        require(group_of(frame, f"goal-{sid}") == group, f"{sid} sits under {group_of(frame, f'goal-{sid}')}")
    before = order_of(frame)
    ask(window, log, "goals-activity")
    time.sleep(2)
    require(order_of(window.read()) == before, "an agent at work moved a row")
    window.click(f"group-{PLANTING}")
    window.wait(lambda f: "seeds" not in order_of(f) and "photos" in order_of(f), "a goal did not fold on its own")
    window.ids.move(0, 0)
    time.sleep(0.5)
    window.png(out / "sidebar-goals-folded.png")
    window.click(f"group-{PLANTING}")
    window.wait(lambda f: order_of(f) == before, "a goal did not open again in the same order")
    ask(window, log, "goals-finish")
    window.wait(lambda f: group_of(f, "goal-tiles") == "Done", "a finished thread did not move to Done")
    after = order_of(window.read())
    require([sid for sid in after if sid != "tiles"] == [sid for sid in before if sid != "tiles"],
            f"finishing one thread reordered the others: {after}")
    window.png(out / "sidebar-goals-finished.png")
    print("Sidebar goals passed", flush=True)
