"""The subagent bar and list on a chat's text box, the tracker's process evidence, and live child steering."""
import json
import time

from parity_driver import apply_rect, require


def journey(window, out, log):
    from shell_acceptance import reset_journey_chat, scroll_rows, set_appearance

    def rect(frame, name):
        return apply_rect(frame["anchors"][name])

    def capture(name):
        window.ids.move(0, 0)
        time.sleep(0.45)  # Let the staggered entrance and hover settle before capturing.
        window.png(out / (name + ".png"))
        (out / (name + ".json")).write_text(json.dumps(window.read()), encoding="utf-8")

    def open_tracker(key):
        window.click(f"session-activity/{key}")
        return window.wait(lambda f: "activity-scroll" in f["anchors"], "tracker panel did not open")

    def evidence_gap(frame):
        # Evidence hangs 8 px below the pill, which stays at the message area's top right.
        panel, pill = rect(frame, "composer-activity-popover"), rect(frame, "composer-activity-pill")
        gap = panel[1] - 1 - pill[3]  # the probe sits inside the panel's 1 px border
        require(abs(gap - 8) <= 1 / 64, f"expected an 8 px gap below the activity pill, measured {gap} px")
        pane, messages = rect(frame, "chat"), rect(frame, "transcript-viewport")
        require(pill[1] >= pane[1] and pill[3] <= messages[1], f"the pill covers messages: {pill} vs {messages}")
        require(abs(pane[2] - pill[2] - 8) <= 1, f"the pill is not at the pane's right: {pill} in {pane}")

    def attached_bar(frame, key):
        """The bar sits on the text box's top edge, a little inside its sides."""
        bar, textbox, pane = (rect(frame, name) for name in (f"subagent-bar/{key}", "composer-input-surface", "chat"))
        require(abs(bar[3] - textbox[1]) <= 1.5, f"the bar is not on the text box: {bar} vs {textbox}")
        require(abs(bar[0] - textbox[0] - 8) <= 1 and abs(textbox[2] - bar[2] - 8) <= 1,
                f"the bar is not inset from the text box: {bar} vs {textbox}")
        require(pane[1] <= bar[1] and textbox[3] <= pane[3] + 1, f"the composer left its pane: {textbox} vs {pane}")
        return bar, textbox

    def messages_at(frame):
        return {name: anchor["rect"] for name, anchor in frame["anchors"].items()
                if name.startswith("transcript-message/") or name == "transcript-viewport"}

    def open_list(key):
        """Click the bar: the list grows up from it, and neither the messages nor the text box move."""
        before = window.read()
        window.click(f"subagent-bar/{key}")
        window.wait(lambda f: "subagent-list" in f["anchors"], "the subagent list did not open")
        time.sleep(0.3)
        frame = window.read()
        bar, textbox = attached_bar(frame, key)
        panel, pane = rect(frame, "subagent-list"), rect(frame, "chat")
        require(abs(panel[3] - bar[1]) <= 1.5 and abs(panel[0] - bar[0]) <= 1.5 and abs(panel[2] - bar[2]) <= 1.5,
                f"the list is not attached to the bar: {panel} vs {bar}")
        require(pane[0] <= panel[0] < panel[2] <= pane[2] and pane[1] <= panel[1] < panel[3] <= pane[3],
                f"the list escaped its pane: {panel} vs {pane}")
        if before["state"]["activeKey"] == key:
            require(rect(before, "composer-input-surface") == textbox, "opening the list moved the text box")
            require(messages_at(before) == messages_at(frame), "opening the list moved the messages")
        return frame

    def list_closed(reason, focused=True):
        return window.wait(lambda f: "subagent-list" not in f["anchors"]
                           and (not focused or f["state"]["draftFocused"]), reason)

    def calls(filename, method):
        path = log.with_name(filename)
        return [row for line in path.read_text().splitlines() if (row := json.loads(line))["method"] == method]

    def drop_file(frame, anchor, path):
        left, top, right, bottom = rect(frame, anchor)
        window.ids.drop_file(window.window, round((left + right) / 2), round((top + bottom) / 2), path)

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
    bar_key = f"subagent-bar/{parent_key}"
    # The pill says the state alone; the count is the bar's.
    frame = window.wait(lambda f: f["anchors"].get(f"session-activity/{parent_key}", {}).get("text", {})
                        .get("label") == "Stalled · last activity just now", "stalled tracker did not paint")
    require(frame["anchors"][bar_key]["text"]["label"] == "18 Active Subagents", "wrong count on the bar")
    require(not any(k.startswith(("activity-process-", "session-card/")) for k in frame["anchors"]),
            "process commands or subagent rows appeared before anything was opened")
    attached_bar(frame, parent_key)
    capture("subagent-bar-closed")

    # The bar toggles its list; Escape and a click elsewhere close it too, and the draft gets the keys.
    open_list(parent_key)
    capture("subagent-list-open")
    window.click(bar_key)
    list_closed("clicking the bar again did not close the list")
    for appearance, glass, name in (("Light", False, "light"), ("Dark", True, "glass")):
        set_appearance(window, appearance, glass)
        capture(f"subagent-bar-{name}")
        open_list(parent_key)
        capture(f"subagent-list-{name}")
        window.ids.key("Escape")
        list_closed("Escape did not close the list and return to the draft")
    set_appearance(window, "Dark", False)

    evidence_gap(open_tracker(parent_key))
    evidence = window.wait(lambda f: all(k in f["anchors"] for k in ("activity-process-passed", "activity-process-failed")),
                           "completed commands are missing from Activity evidence")
    require(not any(k.startswith("session-card/") for k in evidence["anchors"]), "the tracker still lists subagents")
    capture("session-agent-tracker-evidence")
    window.ids.key("Escape")
    window.wait(lambda f: "activity-scroll" not in f["anchors"] and f["state"]["draftFocused"],
                "Escape did not close the panel and return focus")

    # A narrow two-up layout puts the parent's bar beside an unrelated session.
    window.click("new-chat")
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
    frame = open_tracker(sibling_key)
    require(f"subagent-bar/{sibling_key}" not in frame["anchors"] and bar_key in frame["anchors"],
            "the bar is not on its own chat alone")
    require(not any(k.startswith(("activity-process-", "session-card/")) for k in frame["anchors"]),
            "sibling inherited subagents or process commands")
    window.ids.key("Escape")
    window.wait(lambda f: "activity-scroll" not in f["anchors"], "idle panel did not close")

    frame = open_list(parent_key)
    pane = rect(frame, "chat")
    first, second = (rect(frame, f"session-card/worker-{i:02}") for i in (1, 2))
    require(abs(first[3] - first[1] - 48) <= 1 and first[3] <= second[1] + 0.5, "rows are not even and stacked")
    require("session-card/done" not in frame["anchors"] and "session-card/queued" not in frame["anchors"],
            "completed or queued work counted as an active child")
    capture("subagent-list-narrow")
    window.click("chat", from_edge=((pane[2] - pane[0]) // 2, pane[3] - pane[1] - 22))
    list_closed("outside click did not dismiss the list")

    def child(frame):
        return frame["state"]["childSession"] or {}

    def open_last_child():
        """Scroll the open list to its last row and click it: that worker's transcript opens in this tile."""
        frame = open_list(parent_key)
        left, top, right, bottom = rect(frame, "subagent-list")
        target = "session-card/worker-18"

        def visible(frame, key):
            if key not in frame["anchors"]:
                return False
            x1, y1, x2, y2 = rect(frame, key)
            return left <= (x1 + x2) / 2 <= right and top + 3 <= (y1 + y2) / 2 <= bottom - 3

        require(not visible(frame, target), "a long list fit without scrolling")
        scroll_rows(window, (round((left + right) / 2), round((top + bottom) / 2)), 35)
        window.wait(lambda f: visible(f, target) and not visible(f, "session-card/worker-01"),
                    "wheel scrolling did not reach the last worker")
        capture("session-agent-tracker-narrow-scrolled")
        window.click(target)
        return window.wait(lambda f: child(f).get("session") == "activity-worker-18"
                           and child(f).get("messages") == ["Inspect sample 18", "Working on it."]
                           and child(f).get("draftFocused") and child(f).get("canSteer"),
                           "specific child transcript did not open with steering and focus")

    open_last_child()
    window.click("child-session-back")
    window.state(childSession=None, session=parent, tabs=2)

    window.click("draft")
    window.ids.type_ascii("Keep this parent draft")
    original_textbox = rect(window.state(draft="Keep this parent draft"), "composer-input-surface")
    capture("session-agent-tracker-closed")

    extra_lines = "\nSecond line\nThird line\nFourth line"
    window.ids.type_ascii(extra_lines)
    window.state(draft="Keep this parent draft" + extra_lines)
    window.wait(lambda f: rect(f, "composer-input-surface")[1] < original_textbox[1] - 20,
                "multiline draft did not raise the textbox")
    capture("session-agent-tracker-multiline")
    grown = open_list(parent_key)
    require(rect(grown, "composer-input-surface")[1] < original_textbox[1] - 20, "the draft did not stay grown")
    capture("session-agent-tracker-grown")
    window.ids.key("Escape")
    list_closed("the list over a grown draft did not close")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("Keep this parent draft")
    window.state(draft="Keep this parent draft")

    frame = open_last_child()
    require(frame["state"]["tabs"] == 2 and frame["state"]["session"] == parent,
            "opening a child replaced the parent session or added a tab")
    require(frame["state"]["draft"] == "Keep this parent draft", "opening a child overwrote the parent draft")
    capture("session-agent-tracker-child-live")
    open_tracker(sibling_key)
    require(window.read()["state"]["childSession"] is None, "sibling inherited the opened child")
    window.ids.key("Escape")
    window.wait(lambda f: "activity-scroll" not in f["anchors"], "sibling evidence did not dismiss")
    window.click("draft")
    window.ids.type_ascii("Keep this sibling draft")
    window.state(draft="Keep this sibling draft", session=sibling["state"]["session"], running=False)
    window.wait(lambda f: (f["anchors"].get("send", {}).get("ax") or {}).get("disabled") is False,
                "sibling draft was not sendable before tabbing to the child")
    submits = calls("composer-calls.jsonl", "prompt.submit")
    for _ in range(60):
        window.ids.key("Tab", "Shift_L")
        # Each key can land on a different focusable control without activating that pane.
        time.sleep(0.06)
        frame = window.read()
        if any(tab["key"] == parent_key and tab["childDraftFocused"] for tab in frame["state"]["navigationTabs"]):
            break
    else:
        require(False, "Tab never reached the child editor in the other pane")
    require(frame["state"]["session"] == sibling["state"]["session"], "Tab activated the child pane")
    window.ids.type_ascii("Check the final sample")
    window.ids.key("Return")
    frame = window.wait(lambda f: child(f).get("feedback") == "Message queued"
                and child(f).get("messages", [])[-2:] == ["Check the final sample", "worker-18 received your message."],
                "the child did not acknowledge the scoped steering input in its transcript")
    require(calls("composer-calls.jsonl", "prompt.submit") == submits, "child Enter submitted the sibling draft")
    require(any(tab["key"] == sibling_key and tab["draft"] == "Keep this sibling draft"
                for tab in frame["state"]["navigationTabs"]), "child Enter changed the sibling draft")
    capture("session-agent-tracker-child-steered")

    sample = log.with_name("tracker-drop.txt")
    sample.write_text("A synthetic file drop.\n")
    attachments = calls("composer-calls.jsonl", "file.attach")
    drop_file(frame, "child-session-transcript", sample)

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
                and "Worker 18 finished the sample." in child(f).get("messages", [])
                and f["state"]["activityStack"]["subagents"] == 17,
                "child completion did not settle its open transcript and leave the list")
    window.click("child-session-draft")
    window.ids.type_ascii("Unsent after completion")
    window.ids.key("Return")
    window.wait(lambda f: child(f).get("draft") == "Unsent after completion", "completed child lost its draft")
    require(sum('"subagent.steer"' in line for line in log.with_name("child-routes.jsonl").read_text().splitlines()) == 1,
            "a completed child was sent another message")
    capture("session-agent-tracker-child-ended")
    stage.write_text("target-continued")
    window.wait(lambda f: child(f).get("running") and child(f).get("canSteer")
                and child(f).get("session") == "activity-worker-18"
                and child(f).get("draft") == "Unsent after completion"
                and child(f).get("messages", [])[-2:] == [
                    "Worker 18 finished the sample.", "Inspect one more sample."]
                and f["state"]["activityStack"]["subagents"] == 18,
                "continued child did not resume its open transcript and return to the roster")

    stage.write_text("target-read-only")
    window.wait(lambda f: child(f).get("running") and child(f).get("canSteer") is False,
                "a roster-only child still offered steering after a parent rebuild")
    window.click("child-session-send")
    window.click("child-session-draft")
    window.ids.key("Return")
    window.wait(lambda f: child(f).get("draft") == "Unsent after completion", "read-only child lost its draft")
    require(len(calls("child-routes.jsonl", "subagent.steer")) == 1, "read-only child sent a steering RPC")
    window.click("child-session-back")
    frame = window.state(childSession=None, draft="Keep this parent draft", session=parent, tabs=2,
                         composerAttachments=[])
    require(calls("composer-calls.jsonl", "file.attach") == attachments, "child drop uploaded to a parent")
    require(all(tab["attachments"] == 0 for tab in frame["state"]["navigationTabs"]),
            "child drop staged an attachment in another pane")
    # The last one finishes while the list is open: list and bar leave together.
    open_list(parent_key)
    stage.write_text("all-finished")
    window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 0 and bar_key not in f["anchors"]
                and "subagent-list" not in f["anchors"] and f["state"]["draftFocused"]
                and not f["state"]["running"]
                and f["anchors"].get(f"session-activity/{parent_key}", {}).get("text", {}).get("label", "")
                .startswith("Idle ·"), "settled tracker did not return to the normal state")
    stage.unlink()
    capture("session-agent-tracker-settled")
    drop_file(window.read(), "composer-input-surface", sample)
    frame = window.wait(lambda f: any(a["name"] == sample.name and a["ready"]
                                      for a in f["state"]["composerAttachments"]),
                        "parent composer did not accept the same drop")
    require([call["session_id"] for call in calls("composer-calls.jsonl", "file.attach")[len(attachments):]]
            == [parent], "parent drop was routed outside the parent session")
    attachment = frame["state"]["composerAttachments"][0]
    window.click(f"composer-attachment-remove/{parent_key}-{attachment['id']}")
    window.state(composerAttachments=[])
