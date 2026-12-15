"""Native tracker regression: scoped process evidence, roster scrolling, and live child steering."""
import json
import time

from parity_driver import apply_rect, require


def journey(window, out, log):
    from shell_acceptance import reset_journey_chat, scroll_rows, set_appearance

    def rect(frame, name):
        return apply_rect(frame["anchors"][name])

    def capture(name):
        window.ids.move(0, 0)
        time.sleep(0.28)  # Let the entrance and hover settle before capturing on the compositor.
        window.png(out / (name + ".png"))
        (out / (name + ".json")).write_text(json.dumps(window.read()), encoding="utf-8")

    def open_tracker(key):
        window.click(f"session-activity/{key}")
        return window.wait(lambda f: "activity-scroll" in f["anchors"], "tracker panel did not open")

    reset_journey_chat(window)
    set_appearance(window, "Dark", False)
    window.click("draft")
    window.ids.type_ascii("Fixture session tracker")
    window.ids.key("Return")
    frame = window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 18
                        and f["state"]["activityStack"]["processes"] == 2,
                        "fixture did not produce active children and completed process rows")
    parent = frame["state"]["session"]
    parent_key = next(t["key"] for t in frame["state"]["navigationTabs"] if t["session"] == parent)
    count = f"activity-subagent-count/{parent_key}"
    frame = window.wait(lambda f: f["anchors"].get(f"session-activity/{parent_key}", {}).get("text", {})
                        .get("label") == "Stalled · last activity just now", "stalled tracker did not paint")
    require(frame["anchors"][count]["text"]["label"] == "18 active subagents", "wrong tracker count")
    require(not any(k.startswith(("activity-process-", "session-card/")) for k in frame["anchors"]),
            "process commands or child pills appeared above the closed tracker")
    window.click("draft")
    window.ids.type_ascii("Keep this parent draft")
    window.state(draft="Keep this parent draft")
    capture("session-agent-tracker-closed")

    open_tracker(parent_key)
    window.wait(lambda f: "session-card/worker-01" in f["anchors"], "first child pill did not paint")
    capture("session-agent-tracker-roster")
    window.click("activity-switch")
    evidence = window.wait(lambda f: all(k in f["anchors"] for k in ("activity-process-passed", "activity-process-failed")),
                           "completed commands are missing from Activity evidence")
    require("session-card/worker-01" not in evidence["anchors"], "diagnostics cover an exposed roster")
    capture("session-agent-tracker-evidence")
    window.ids.key("Escape")
    window.wait(lambda f: "activity-scroll" not in f["anchors"] and f["state"]["draftFocused"],
                "Escape did not close the panel and return focus")

    # A narrow two-up layout puts the parent tracker beside an unrelated session.
    window.ids.key("Return", "Control_L", "Alt_L")
    window.state(tabs=2, session=None, draft="")
    window.click("draft")
    window.ids.type_ascii("Synthetic neighbor")
    window.ids.key("Return")
    sibling = window.wait(lambda f: f["state"]["tabs"] == 2 and f["state"]["session"]
                          and f["state"]["session"] != parent, "sibling tile did not open")
    sibling_key = next(t["key"] for t in sibling["state"]["navigationTabs"]
                       if t["session"] == sibling["state"]["session"])
    window.click("layout-columns")
    window.resize("narrow")
    window.wait(lambda f: f"session-activity/{sibling_key}" in f["anchors"], "idle tracker did not hydrate")
    open_tracker(sibling_key)
    frame = window.wait(lambda f: "activity-switch" not in f["anchors"], "idle tracker did not open evidence")
    require(f"activity-subagent-count/{sibling_key}" not in frame["anchors"], "sibling inherited children")
    require(not any(k.startswith(("activity-process-", "session-card/")) for k in frame["anchors"]),
            "sibling inherited roster or process commands")
    window.ids.key("Escape")
    window.wait(lambda f: "activity-scroll" not in f["anchors"], "idle panel did not close")

    open_tracker(parent_key)
    time.sleep(0.28)
    frame = window.read()
    panel, pane = rect(frame, "composer-activity-popover"), rect(frame, "chat")
    require(pane[0] <= panel[0] < panel[2] <= pane[2] and pane[1] <= panel[1] < panel[3] <= pane[3],
            f"panel escaped its parent pane: {panel} vs {pane}")
    first, second = (rect(frame, f"session-card/worker-{i:02}") for i in (1, 2))
    require(first[3] - first[1] >= 50 and first[3] < second[1], "pills are not generously sized and stacked")
    require("session-card/done" not in frame["anchors"] and "session-card/queued" not in frame["anchors"],
            "completed or queued work counted as an active child")
    window.click("chat", from_edge=((pane[2] - pane[0]) // 2, pane[3] - pane[1] - 22))
    window.wait(lambda f: "activity-scroll" not in f["anchors"], "outside click did not dismiss the panel")
    open_tracker(parent_key)
    time.sleep(0.28)

    # The probe inside the scroll container moves with its content. Freeze the viewport before scrolling.
    viewport = rect(window.read(), "activity-scroll")

    def visible(frame, key):
        if key not in frame["anchors"]:
            return False
        left, top, right, bottom = viewport
        x1, y1, x2, y2 = rect(frame, key)
        return left <= (x1 + x2) / 2 <= right and top + 3 <= (y1 + y2) / 2 <= bottom - 3

    target = "session-card/worker-18"
    frame = window.read()
    require(not visible(frame, target), "long roster fit without scrolling")
    left, top, right, bottom = rect(frame, "activity-scroll")
    scroll_rows(window, (round((left + right) / 2), round((top + bottom) / 2)), 35)
    window.wait(lambda f: visible(f, target) and not visible(f, "session-card/worker-01"),
                "wheel scrolling did not reach the last worker")
    capture("session-agent-tracker-narrow-scrolled")
    window.click(target)

    def child(frame):
        return frame["state"]["childSession"] or {}

    frame = window.wait(lambda f: child(f).get("session") == "activity-worker-18"
                        and child(f).get("messages") == ["Inspect sample 18", "Working on it."]
                        and child(f).get("draftFocused"), "specific child transcript did not open and focus")
    require(frame["state"]["tabs"] == 2 and frame["state"]["session"] == parent,
            "opening a child replaced the parent session or added a tab")
    require(frame["state"]["draft"] == "Keep this parent draft", "opening a child overwrote the parent draft")
    capture("session-agent-tracker-child-live")
    open_tracker(sibling_key)
    require(window.read()["state"]["childSession"] is None, "sibling inherited the opened child")
    window.ids.key("Escape")
    window.wait(lambda f: "activity-scroll" not in f["anchors"], "sibling evidence did not dismiss")
    window.click("child-session-draft")
    window.wait(lambda f: child(f).get("id") == "worker-18" and child(f).get("draftFocused"),
                "switching panes lost the original child view")
    window.ids.type_ascii("Check the final sample")
    window.ids.key("Return")
    window.wait(lambda f: child(f).get("feedback") == "Message queued"
                and child(f).get("messages", [])[-2:] == ["Check the final sample", "worker-18 received your message."],
                "the child did not acknowledge the scoped steering input in its transcript")
    capture("session-agent-tracker-child-steered")

    routes = [json.loads(line) for line in log.with_name("child-routes.jsonl").read_text().splitlines()]
    require([r for r in routes if r["method"] == "subagent.steer"] == [
        {"method": "subagent.steer", "session_id": parent, "subagent_id": "worker-18", "text": "Check the final sample"},
    ], f"steering went to the wrong child or parent: {routes}")
    reads = [r for r in routes if r["method"] == "session.transcript"]
    require(len(reads) >= 3 and all(r["session_id"] == parent and r["subagent_id"] == "worker-18" for r in reads)
            and any(r.get("cursor") for r in reads), "child reads did not page through the parent scope")
    composer = [json.loads(line) for line in log.with_name("composer-calls.jsonl").read_text().splitlines()]
    require(not any(r["method"] == "session.resume" and r["session_id"] == "activity-worker-18" for r in composer),
            "native opening attempted to resume the live child")

    stage = log.with_name("activity-stage")
    stage.write_text("target-finished")
    window.wait(lambda f: child(f).get("running") is False
                and "Worker 18 finished the sample." in child(f).get("messages", []),
                "child completion did not settle its open transcript")
    window.click("child-session-draft")
    window.ids.type_ascii("Unsent after completion")
    window.ids.key("Return")
    window.wait(lambda f: child(f).get("draft") == "Unsent after completion", "completed child lost its draft")
    require(sum('"subagent.steer"' in line for line in log.with_name("child-routes.jsonl").read_text().splitlines()) == 1,
            "a completed child was sent another message")
    capture("session-agent-tracker-child-ended")
    window.click("child-session-back")
    window.state(childSession=None, draft="Keep this parent draft", session=parent, tabs=2)
    window.wait(lambda f: f["anchors"].get(count, {}).get("text", {}).get("label") == "17 active subagents",
                "completed child remained in the tracker")
    stage.write_text("all-finished")
    window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 0 and count not in f["anchors"]
                and not f["state"]["running"]
                and f["anchors"].get(f"session-activity/{parent_key}", {}).get("text", {}).get("label", "")
                .startswith("Idle ·"), "settled tracker did not return to the normal state")
    stage.unlink()
    capture("session-agent-tracker-settled")
