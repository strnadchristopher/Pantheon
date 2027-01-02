"""The out-of-usage card above the text box, messages sent meanwhile waiting in order until it goes: Wait then a changed mind, another client's choice clearing
it, Dismiss, and the new chat linked when compaction failed. The unsent draft survives all of it, and the
client never retries or continues a turn itself. A waiting `/skill` cut off while it is expanded, by the
gateway or by the whole app dying, never leaves on a paid login."""
import json
import os
import signal
import time

from parity_driver import apply_rect, eventually, require

DRAFT = "keep this unsent draft"
CARD = "usage-hold"
CHAT = "synthetic-096"
SKILL = "/release-notes for Friday"


def saved_chat(window):
    """The saved workspace file, its document, and this chat in it."""
    for path in (window.private / "state").rglob("*.json"):
        try:
            document = json.loads(path.read_text())
            return path, document, next(t for t in document["state"]["tiles"] if t.get("stored") == CHAT)
        except (OSError, ValueError, KeyError, TypeError, StopIteration):
            continue
    return None


def saved_mid_send(window):
    """The hold is over on disk too: the /skill is leaving, not waiting for a choice any more."""
    found = saved_chat(window)
    return found and (found[2].get("optimistic") or any(m.get("settled") for m in found[2].get("outbox", [])))


def reopen_behind_16_chats(window):
    """Start the app again on its saved state, with 16 other chats open ahead of this one."""
    path, document, chat = saved_chat(window)
    saved = document["state"]
    top = max(tile["key"] for tile in saved["tiles"] + saved.get("parked", []))
    others = [{"key": top + n, "create_id": "", "text": "", "expanded": False, "title": f"Other chat {n}",
               "stored": f"synthetic-{n:03d}"}
              for n in range(1, 17)]
    saved.update(tiles=[*others, chat], active=others[0]["key"])
    path.write_text(json.dumps(document))
    again = type(window)(window.runner, private=window.private)
    window.__dict__.update(again.__dict__)  # the runner goes on with, and stops, the new process
    window.ready()
    tabs = [tab["session"] for tab in window.read()["state"]["navigationTabs"]]
    require({chat["stored"] for chat in others} <= set(tabs) and CHAT not in tabs, f"reopened with {tabs}")


def journey(window, out, log):
    def run_out(text):
        window.click("draft")
        window.ids.key("End")  # no modifier keys here: the build host's test display can drop them
        for _ in window.read()["state"]["draft"]:
            window.ids.key("BackSpace")
        window.state(draft="")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")
        window.wait(lambda f: f["state"]["running"] and f["state"]["draft"] == "", "the turn did not start")
        window.ids.type_ascii(DRAFT)
        window.state(draft=DRAFT)
        window.wait(lambda f: f"{CARD}/switch:claude-1" in f["anchors"] and "draft" in f["anchors"]
                    and "turn-retry-yes" not in f["anchors"], "the card did not join the text box")

    def cleared(why):
        return window.wait(lambda f: CARD not in f["anchors"] and "draft" in f["anchors"]
                           and f["state"]["draft"] == DRAFT, why)

    def choices():
        rows = [json.loads(line) for line in log.with_name("composer-calls.jsonl").read_text().splitlines()]
        require(not [r for r in rows if r["method"] == "prompt.retry_with"], "the client retried the turn itself")
        return log.with_name("usage-hold-calls").read_text().split()

    def submitted():
        rows = [json.loads(line) for line in log.with_name("composer-calls.jsonl").read_text().splitlines()]
        return len([r for r in rows if r["method"] == "prompt.submit"])

    def waiting():
        return sum(tab["outbox"] for tab in window.read()["state"]["navigationTabs"])

    def send(text):
        window.click("draft")
        window.ids.key("End")
        for _ in window.read()["state"]["draft"]:
            window.ids.key("BackSpace")
        window.state(draft="")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")
        window.state(draft="")

    run_out("run out of usage once")
    window.png(out / "usage-hold-offered-wide.png")
    before = submitted()
    send("held message one")
    send("held message two")
    time.sleep(1.5)  # longer than the outbox takes to try its head again
    require(waiting() == 2 and submitted() == before, "a message left during the hold")
    window.png(out / "usage-hold-messages-waiting.png")
    window.ids.type_ascii(DRAFT)
    window.state(draft=DRAFT)
    window.click(f"{CARD}/wait")
    window.wait(lambda f: f"{CARD}/wait" not in f["anchors"] and f"{CARD}/switch:claude-1" in f["anchors"],
                "Wait did not quiet the card")
    window.png(out / "usage-hold-waiting-wide.png")
    window.click(f"{CARD}/switch:claude-1")
    window.wait(lambda f: CARD in f["anchors"] and f"{CARD}/dismiss" not in f["anchors"], "no switching progress")
    window.png(out / "usage-hold-switching-wide.png")
    cleared("the finished switch did not give the text box back")
    require(choices() == ["wait", "switch:claude-1"], f"choices sent: {choices()}")
    window.wait(lambda f: not sum(tab["outbox"] for tab in f["state"]["navigationTabs"]) and not f["state"]["running"],
                "the held messages did not leave")
    said = [text for role, text in (m[:2] for m in window.read()["state"]["messages"]) if role == "user" and "held message" in text]
    require(submitted() == before + 2 and said == ["held message one", "held message two"], f"held messages sent: {said}")

    run_out("run out again")
    log.with_name("usage-hold-other").touch()
    cleared("another client's choice did not clear the card")
    require(len(choices()) == 2, "this window sent a choice of its own")

    # The chat ends up on a paid login after all: nothing that waited leaves by itself.
    run_out("run out before a paid login")
    before = submitted()
    log.with_name("usage-hold-login").write_text("fork-deepseek")
    send("costs money")
    window.ids.type_ascii(DRAFT)
    window.state(draft=DRAFT)
    window.click(f"{CARD}/switch:claude-1")
    cleared("the switch before a paid login did not finish")
    window.wait(lambda f: "outbox-send/0" in f["anchors"], "the message has no Send on a paid login")
    require(waiting() == 1 and submitted() == before, "a waiting message left on a paid login")
    window.png(out / "usage-hold-paid-login.png")
    log.with_name("usage-hold-login").unlink()
    window.click("outbox-edit/0")
    window.wait(lambda f: "costs money" in f["state"]["draft"], "Edit did not take the message back")

    # A subagent still running stays reachable on the card, and on the text box once it is back.
    run_out("run out with a subagent")
    frame = window.read()
    bar = f"subagent-bar/{frame['state']['activeKey']}"
    require(bar in frame["anchors"], "the held chat has no subagent bar")
    require(apply_rect(frame["anchors"][bar])[1] >= apply_rect(frame["anchors"][CARD])[3] - 1.5,
            "the bar is not on the text box under the usage card")
    window.click(bar)
    window.wait(lambda f: "session-card/helper" in f["anchors"], "the held chat's subagent is not listed")
    time.sleep(0.3)
    window.png(out / "usage-hold-subagents.png")
    window.ids.key("Escape")
    window.wait(lambda f: "subagent-list" not in f["anchors"], "Escape did not close the list on the card")
    window.click(f"{CARD}/dismiss")
    require(bar in cleared("Dismiss did not give the text box back")["anchors"], "the bar left with the card")
    window.click(bar)
    window.wait(lambda f: "activity-stop-subagent-helper" in f["anchors"], "the list did not open on the text box")
    time.sleep(0.3)  # the list slides up; press Stop where it comes to rest
    window.click("activity-stop-subagent-helper")
    window.wait(lambda f: f["state"]["activityStack"]["subagents"] == 0, "Stop did not end the last subagent")
    window.wait(lambda f: not any(k.startswith("subagent-") for k in f["anchors"]),
                "the list or bar outlived the last subagent")
    window.wait(lambda f: f["state"]["draftFocused"], "the draft did not get the keys back")

    window.resize("narrow")
    run_out("run out in a narrow window")
    window.png(out / "usage-hold-offered-narrow.png")
    # Dismiss leaves the subscription spent: what waited stays, and never blocks a new message.
    before = submitted()
    send("kept message one")
    send("kept message two")
    window.ids.type_ascii(DRAFT)
    window.state(draft=DRAFT)
    window.click(f"{CARD}/dismiss")
    cleared("Dismiss did not give the text box back")
    time.sleep(1.5)
    require(waiting() == 2 and submitted() == before, "a dismissed hold sent its waiting messages")
    window.wait(lambda f: "outbox-send/1" in f["anchors"], "the kept messages have no Send")
    window.png(out / "usage-hold-dismissed-narrow.png")
    send("a new message")
    window.wait(lambda f: submitted() == before + 1 and not f["state"]["running"], "kept messages blocked a new one")
    require(waiting() == 2, "the new message took the kept ones with it")
    window.click("outbox-send/0")
    # The reply moves the row that is left: press Edit once it has arrived.
    window.wait(lambda f: ["assistant", "Fixture reply: kept message one"] in [list(m[:2]) for m in f["state"]["messages"]]
                and not f["state"]["running"], "Send did not send the kept message")
    require(submitted() == before + 2, "Send sent more than the kept message")
    window.click("outbox-edit/0")
    window.state(draft="kept message two")
    require(waiting() == 0 and submitted() == before + 2, "Edit did not only take the message back")

    window.resize("wide")
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("appearance-light")
    window.wait(lambda f: f["state"]["shell"].get("appearance") == "Light", "Light did not apply")
    window.ids.key("Escape")
    window.ready()
    run_out("run out in the light")
    window.png(out / "usage-hold-offered-light.png")
    send("follow the work")
    window.ids.type_ascii(DRAFT)
    window.state(draft=DRAFT)
    window.click(f"{CARD}/switch:fork-openai")
    cleared("the fallback did not give the text box back")
    window.wait(lambda f: "usage-hold-open-chat" in f["anchors"], "the new chat is not linked")
    window.png(out / "usage-hold-new-chat-light.png")
    window.click("usage-hold-open-chat")
    window.wait(lambda f: ["assistant", "Continuing from the earlier chat."]
                in [list(m) for m in f["state"]["messages"]], "the link did not open the new chat")
    window.wait(lambda f: ["user", "follow the work"] in [list(m[:2]) for m in f["state"]["messages"]]
                and not sum(tab["outbox"] for tab in f["state"]["navigationTabs"]),
                "the held message did not follow the work to its new chat")
    sent = [json.loads(line) for line in log.with_name("composer-calls.jsonl").read_text().splitlines()]
    sent = [r for r in sent if r["method"] == "prompt.submit"][-1]
    require(sent["session_id"] == "usage-hold-moved" and sent["queued"], f"the held message was sent as: {sent}")

    # A waiting /skill is expanded first. Cut off there, it must read the login again before it goes.
    from shell_acceptance import reveal_row

    def open_chat():
        reveal_row(window, "stored:" + CHAT)
        window.click("stored:" + CHAT, from_edge=(18, 18))
        window.state(session=CHAT, refreshing=False)

    def switch_with_skill(prompt, cut=None):
        run_out(prompt)
        sent = submitted()
        send(SKILL)
        require(waiting() == 1, "the /skill did not wait")
        if cut:
            log.with_name("usage-hold-was-cut").unlink(missing_ok=True)
            log.with_name("usage-hold-cut").write_text(cut)
        window.click(f"{CARD}/switch:claude-1")
        if cut:
            eventually(log.with_name("usage-hold-was-cut").exists, bool, "the /skill was never expanded")
        return sent

    def left_on_paid(sent):
        window.wait(lambda f: submitted() > sent or "outbox-send/0" in f["anchors"], "the cut-off /skill is gone")
        time.sleep(1.5)
        return submitted() > sent

    open_chat()
    before = switch_with_skill("run out before a skill")
    window.wait(lambda f: ["user", "Draft synthetic release notes."] in [list(m[:2]) for m in f["state"]["messages"]]
                and not f["state"]["running"], "the waiting /skill did not go out expanded on a subscription")
    require(submitted() == before + 1 and waiting() == 0, "the waiting /skill did not leave once")

    leaks = []
    before = switch_with_skill("run out before the gateway dies", "drop")
    if left_on_paid(before):
        leaks.append("a disconnect")
    else:
        window.png(out / "usage-hold-skill-disconnected.png")
        window.click("outbox-edit/0")
        window.state(draft=SKILL)
    log.with_name("usage-hold-login").unlink()

    before = switch_with_skill("run out before the app dies", "stall")
    eventually(lambda: saved_mid_send(window), bool, "the leaving /skill was never saved")
    os.killpg(window.proc.pid, signal.SIGKILL)
    window.proc.wait()
    reopen_behind_16_chats(window)
    window.ids.key("w", "Control_L")  # 16 chats is the limit: close one to make room for this one
    window.wait(lambda f: len(f["state"]["navigationTabs"]) < 16, "no chat closed to make room")
    open_chat()
    window.ids.key("f", "Control_L", "Alt_L")  # a sixteenth of the window is too short to show the message
    window.wait(lambda f: f["state"]["fullscreen"] == f["state"]["activeKey"], "the chat did not fill the window")
    if left_on_paid(before):
        leaks.append("a restart")
    require(not leaks, f"a waiting /skill left on a paid login after {' and '.join(leaks)}")
    window.png(out / "usage-hold-skill-restarted.png")
    log.with_name("usage-hold-login").unlink()
    window.click("outbox-send/0")
    window.wait(lambda f: submitted() == before + 1 and waiting() == 0 and not f["state"]["running"],
                "Send did not send the kept /skill")
