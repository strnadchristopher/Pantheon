"""One line for each ask and one dot for each thread (`work`), in the sidebar and in the main agent's list.

An ask with several threads is one line that opens to them; an ask with one thread is that chat's row. Finished work
is Ready for Review until the person says they have seen it, and only a change of state moves a line."""
import time

from parity_driver import apply_rect, require
from sidebar_groups_acceptance import looks

COAST, PLANTING, BOOK = "ask:goal:p_trail:Coast walk release", "ask:goal:p_garden:Spring planting", "ask:goal:p_trail:Guest book"


def lines(frame):
    """Every ask and chat line in the sidebar, top to bottom."""
    names = [name for name in frame["anchors"] if name.startswith(("stored:goal-", "ask:", "thread:side:"))]
    return sorted(names, key=lambda name: apply_rect(frame["anchors"][name])[1])


def group_of(frame, line):
    anchors = frame["anchors"]
    if line not in anchors:
        return None
    top = apply_rect(anchors[line])[1]
    above = [(apply_rect(anchors[name])[1], name) for name in anchors
             if name.startswith("group-") and name != "group-new" and apply_rect(anchors[name])[1] <= top]
    return max(above)[1].removeprefix("group-") if above else None


def ask(window, log, name):
    """Have the fixture act, and wait until it has."""
    flag = log.with_name(name)
    flag.touch()
    window.wait(lambda _: not flag.exists(), f"the fixture did not take {name}")


def panel_journey(window, out):
    """The same asks beside the main agent's chat, where a result says what it is and how to use it."""
    window.runner.contract["viewports"]["asks"] = [1440, 1100]
    window.resize("asks")
    window.click("noah-home")
    window.wait(lambda f: "attention-headline" in f["anchors"], "the list beside the main chat has no headline")
    time.sleep(0.5)
    window.ids.move(0, 0)
    window.png(out / "asks-panel.png")
    frame = window.read()
    groups = {group["key"]: group["count"] for group in frame["state"]["oracle"]["panel"]["groups"]}
    require(groups == {"needs_you": 1, "running": 3, "review": 2, "done": 0}, f"wrong groups: {groups}")
    window.click("attention-row:goal-form")
    window.wait(lambda f: "thread:panel:goal-notes" in f["anchors"], "the ask did not open to its threads")
    window.ids.move(0, 0)
    time.sleep(0.3)
    window.png(out / "asks-panel-open.png")
    window.click("attention-reviewed:goal-form")
    window.wait(lambda f: {g["key"]: g["count"] for g in f["state"]["oracle"]["panel"]["groups"]}["review"] == 1,
                "Looks good did not move the ask to Done")


def journey(window, out, log):
    window.wait(lambda f: len(lines(f)) >= 6, "the staged asks are not listed")
    looks(window, out, "asks")
    frame = window.read()
    require(lines(frame) == [COAST, "ask:ask:plan", PLANTING, "stored:goal-bread", BOOK, "stored:goal-compost"],
            f"wrong lines: {lines(frame)}")
    for line, group in ((COAST, "Needs You"), (PLANTING, "In Progress"), ("stored:goal-bread", "In Progress"),
                        (BOOK, "Ready for Review")):
        require(group_of(frame, line) == group, f"{line} sits under {group_of(frame, line)}")
    before = lines(frame)
    ask(window, log, "goals-activity")
    time.sleep(2)
    require(lines(window.read()) == before, "an agent at work moved a line")
    window.click(PLANTING)
    window.wait(lambda f: {"stored:goal-seeds", "stored:goal-beds"} <= set(lines(f)), "the ask did not open to its threads")
    window.ids.move(0, 0)
    time.sleep(0.5)
    window.png(out / "asks-open.png")
    window.click(PLANTING)
    window.wait(lambda f: lines(f) == before, "the ask did not close again in the same order")
    ask(window, log, "goals-finish")
    time.sleep(1)
    require(lines(window.read()) == before, "one finished thread moved an ask that still needs the person")
    panel_journey(window, out)
    window.click("work-headline")
    window.wait(lambda f: "results-artifacts" in f["anchors"], "the headline did not open History")
    print("Asks passed", flush=True)
