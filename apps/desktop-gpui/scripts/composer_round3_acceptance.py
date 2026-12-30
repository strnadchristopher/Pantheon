"""Round-three dock acceptance, through real controls and isolated synthetic gates."""
import json
import time
from parity_driver import apply_rect, require


def journey(window, out, log):
    from shell_acceptance import reset_journey_chat, set_appearance
    reset_journey_chat(window)
    directory = log.parent
    calls_file = directory / "composer-calls.jsonl"

    def calls():
        return [json.loads(line) for line in calls_file.read_text().splitlines()]

    def shot(name, park_pointer=True):
        if park_pointer:
            window.ids.move(0, 0)
        window.png(out / ("composer-" + name + ".png"))
        (out / ("composer-" + name + ".json")).write_text(json.dumps(window.read()))

    def draft(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text)

    def settled():
        return window.wait(lambda f: f["state"]["session"] and not f["state"]["running"]
                           and not f["state"]["refreshing"]
                           and not (f["state"].get("optimisticSend") or {}).get("visible"), "send did not settle")

    def open_effort():
        window.click("composer-effort-track")
        window.state(effortSaving=False)

    def close_effort():
        window.ids.key("Escape")
        window.state(draftFocused=True)

    def gate(kind):
        path = directory / ("composer-" + kind + "-hold")
        path.touch()
        return path

    # A warm catalog renders from cache. Opening may revalidate it once in the background, never force a refresh.
    before = len(calls())
    started = time.monotonic()
    window.click("model-pill")
    window.wait(lambda f: "model-option-Second Model" in f["anchors"], "cached rows were not painted")
    elapsed = (time.monotonic() - started) * 1000
    shot("model-open-instant")
    reads = [call for call in calls()[before:] if call["method"] == "model.options"]
    require(len(reads) <= 1 and not any(call.get("refresh") for call in reads),
            f"opening a warm picker did more than one background revalidation: {reads}")
    (out / "composer-model-latency.json").write_text(json.dumps({"driver_click_to_observed_rows_ms": elapsed, "open_rpcs": len(reads)}))
    window.ids.key("Escape")
    window.ready()

    hold = gate("create")
    try:
        draft("A new chat appears before creation returns")
        window.ids.key("Return")
        window.wait(lambda f: "composer-send-pending" in f["anchors"] and f["state"]["draft"] == "", "new-chat optimistic bubble was delayed")
        require(window.read()["state"]["session"] is None, "create gate did not hold")
        shot("send-new-chat-pending")
    finally:
        hold.unlink(missing_ok=True)
    settled()

    hold = gate("send")
    try:
        draft("This message is waiting for acknowledgement")
        window.ids.key("Return")
        window.wait(lambda f: "composer-send-pending" in f["anchors"] and not f["state"]["draft"], "send was not optimistic")
        shot("send-pending")
    finally:
        hold.unlink(missing_ok=True)
    frame = settled()
    require(sum(role == "user" and text == "This message is waiting for acknowledgement" for role, text in frame["state"]["messages"]) == 1, "acknowledgement duplicated the user row")

    # Stage a synthetic image and prove its retry keeps the same payload.
    private = window.observe.parent
    (private / "composer-files.json").write_text(json.dumps([str(private / "preview.png")]))
    window.click("composer-attach")
    window.wait(lambda f: len(f["state"]["composerAttachments"]) == 1 and f["state"]["composerAttachments"][0]["ready"], "image did not stage")
    (directory / "composer-send-fail").touch()
    draft("Keep my message when delivery fails")
    window.ids.key("Return")
    window.wait(lambda f: "composer-send-failed" in f["anchors"], "failed bubble was not retained")
    failed_id = window.read()["state"]["optimisticSend"]["id"]
    shot("send-failed")
    window.click("composer-send-retry")
    settled()
    sent = [call for call in calls() if call.get("input_id") == failed_id]
    require(len(sent) == 2, "retry changed the admission key or sent more than once")
    require(all(call["attachments"] == 1 for call in sent), "retry lost the staged attachment")
    shot("send-retried")

    (directory / "composer-send-fail").touch()
    draft("Recover this text for editing")
    window.ids.key("Return")
    window.wait(lambda f: "composer-send-failed" in f["anchors"], "second failure was not retained")
    window.click("composer-send-edit")
    window.state(draft="Recover this text for editing")
    window.ids.key("Return")
    settled()

    hold = gate("model")
    try:
        window.click("model-pill")
        window.click("model-option-Second Model")
        window.state(composerModel="second-model", effortSaving=True)
        shot("model-saving")
        window.click("model-pill")
        window.wait(lambda f: f["state"]["effortSaving"] and "model-option-Mock Model" in f["anchors"],
                    "cached models disappeared while a settings write was pending")
        window.click("model-option-Mock Model")
        window.state(overlay="model-picker", composerModel="second-model", effortSaving=True)
        shot("model-open-while-saving")
        window.ids.key("Escape")
        window.ready()
        # The switch may still ask for confirmation, so Enter takes the message and holds it until it settles.
        submits = sum(call["method"] == "prompt.submit" for call in calls())
        draft("Send after the model is saved")
        window.ids.key("Return")
        shot("send-model-pending")
        window.wait(lambda f: f["state"]["effortSaving"] and not f["state"]["draft"]
                    and sum(tab["outbox"] for tab in f["state"]["navigationTabs"]) == 1,
                    "Send did not take the message while the model was saving")
        require(sum(call["method"] == "prompt.submit" for call in calls()) == submits, "a message left before its model was saved")
    finally:
        hold.unlink(missing_ok=True)
    window.wait(lambda f: not f["state"]["effortSaving"]
                and not sum(tab["outbox"] for tab in f["state"]["navigationTabs"]), "the held message never left")
    settled()
    require(sum(call["method"] == "prompt.submit" for call in calls()) == submits + 1, "the held message did not send once")
    window.click("model-pill")
    window.click("model-option-Mock Model")
    window.state(composerModel="mock-model", effortSaving=False)

    # Keyboard stops and optimistic effort paint while the owner is held.
    open_effort()
    window.ids.key("Home")
    window.state(effort="low", effortSaving=False)
    shot("effort-low")
    for effort in ("medium", "high", "max"):
        window.ids.key("Right")
        window.state(effort=effort, effortSaving=False)
        time.sleep(0.2)
        shot("effort-" + effort)
    hold = gate("effort")
    try:
        window.ids.key("Home")
        window.state(effort="low", effortSaving=True)
        shot("effort-saving")
        # A second local edit must stay visible while the first receipt is pending.
        window.ids.key("End")
        window.state(effort="max", effortSaving=True)
    finally:
        hold.unlink(missing_ok=True)
    window.state(effort="max", effortSaving=False)
    hold = gate("effort")
    try:
        (directory / "composer-effort-fail").touch()
        window.ids.key("Home")
        window.state(effort="low", effortSaving=True)
        draft("Keep this message if its settings fail")
        window.ids.key("Return")
        window.wait(lambda f: "composer-send-pending" in f["anchors"] and not f["state"]["draft"], "effort save blocked local send paint")
    finally:
        hold.unlink(missing_ok=True)
    window.state(effort="max", effortSaving=False)
    window.wait(lambda f: "composer-send-failed" in f["anchors"], "failed settings silently sent under the old configuration")
    shot("effort-rollback")
    shot("send-settings-failed")
    window.click("composer-send-edit")
    window.state(draft="Keep this message if its settings fail")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.state(draft="")

    # Pointer preview is continuous and can stop between supported levels.
    open_effort()
    left, top, right, bottom = apply_rect(window.read()["anchors"]["composer-effort-track"])
    middle = round((top + bottom) / 2)
    window.ids.move_in_client(window.window, round(left + 14), middle)
    window.ids.button(True)
    window.ids.move_in_client(window.window, round(left + 14 + (right-left-28) * .42), middle)
    time.sleep(0.1)
    shot("effort-mid-animation", park_pointer=False)
    window.ids.button(False)
    window.state(effortSaving=False)
    require("composer-effort" in window.read()["anchors"], "pointer choice hid the rail")
    close_effort()

    window.wait(lambda f: "composer-activity-pill" in f["anchors"], "activity pill was not painted")
    shot("activity-pill")
    window.click("composer-activity-pill")
    frame = window.wait(lambda f: "composer-activity-popover" in f["anchors"], "activity popover did not open")
    pill = apply_rect(frame["anchors"]["composer-activity-pill"])
    popover = apply_rect(frame["anchors"]["composer-activity-popover"])
    require(popover[1] >= pill[3] - 2, "activity evidence did not open below its pill")
    require(not any(name.startswith("subagent-") for name in frame["anchors"]),
            "a chat with no subagents has a subagent bar or list")
    shot("activity-popover")
    window.click("composer-activity-pill")

    def fullwidth(count, suffix=""):
        frame = window.read()
        surface = apply_rect(frame["anchors"]["composer-input-surface"])
        tile = apply_rect(frame["anchors"]["chat"])
        require(abs(surface[0] - tile[0]) < 2 and abs(surface[2] - tile[2]) < 2, "composer border is inset from its session")
        shot(f"fullwidth-{count}tiles{suffix}")

    for glass in (False, True):
        set_appearance(window, "Walglass" if glass else "Dark", glass)
        fullwidth(1, "-glass" if glass else "")
        open_effort()
        shot("effort-glass" if glass else "effort-dark")
        close_effort()
        if glass:
            shot("activity-pill-glass")
            window.click("composer-activity-pill")
            window.wait(lambda f: "composer-activity-popover" in f["anchors"], "glass activity evidence missing")
            shot("activity-popover-glass")
            window.click("composer-activity-pill")
    set_appearance(window)
    for count in (2, 3):
        if count == 3:
            # Three 320px-minimum tiles need at least 960px beside the sidebar.
            window.runner.contract["viewports"]["composer-three"] = [1600, 900]
            window.resize("composer-three")
        window.ids.key("Return", "Control_L", "Alt_L")
        window.state(tabs=count)
        window.click("layout-columns")
        fullwidth(count)
        set_appearance(window, "Walglass", True)
        fullwidth(count, "-glass")
        set_appearance(window)
    # Narrow tiles retain the inline rail.
    open_effort()
    shot("effort-narrow")
    window.ids.key("Escape")
    window.state(draftFocused=True)
    window.resize("wide")
    # A double click on a close button: the second press reaches a pane that is already gone.
    tabs = window.read()["state"]["tabs"]
    window.click(next(name for name in window.read()["anchors"] if name.startswith("tile-close-")))
    window.ids.button(True, 1)
    window.ids.button(False, 1)
    window.wait(lambda f: 1 <= f["state"]["tabs"] < tabs, "closing a tile twice lost the window")
    reset_journey_chat(window)
