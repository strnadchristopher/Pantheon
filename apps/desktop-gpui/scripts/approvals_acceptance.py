"""Approvals journey (`PARITY_APPROVALS_ONLY=1`), synthetic only (`approvals_fixture.py`).
`PARITY_APPROVALS_PART=chats` or `=settings` runs one half, so two lanes can share the work.

Real pointer and keys, in dark and light. In a chat: an approval pending, on its way, approved, denied and
timed out (then asked for again, and dismissed), a command with all its choices, and questions. In the lists:
an approval beside a question, an approval that timed out and a stopped task, in Oracle's attention panel, on
the project board and in the sidebar. In Settings: auto-approve on, asking first, the time to answer,
removing what was always allowed until nothing is left, a gateway that fails and one that is older.
"""
import json
import os
import time

from parity_driver import require
from slow_answers import double_click, hold, release, sent, stays


def prompts(frame):
    return frame["state"]["prompts"]


def shot(window, out, name, settle=0.3):
    time.sleep(settle)
    window.png(out / f"{name}.png")
    (out / f"{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


def ask(window, text, shown):
    window.wait(lambda f: not f["state"]["running"] and not prompts(f)["open"], "the last turn did not settle")
    window.click("draft")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii(text)
    window.state(draft=text, refreshing=False)  # Enter does nothing while the chat re-reads itself
    window.ids.key("Return")
    return window.wait(lambda f: prompts(f)["open"] == [shown], f"{text!r} did not show {shown!r}")


def receipt(window, *words):
    return window.wait(lambda f: prompts(f)["receipt"] == list(words) and "composer-prompt-receipt" in f["anchors"],
                       f"no receipt {words}")


def check_chat(window, out, log, look):
    frame = ask(window, "Tidy the agent notes", "Write to AGENTS.md?")
    require(50 <= prompts(frame)["left"] <= 60 and "composer-prompt-clock" in frame["anchors"], "no countdown")
    require("composer-prompt/session" not in frame["anchors"], "a protected write offers a standing grant")
    shot(window, out, f"pending-{look}", 1.2)
    require(prompts(window.read())["left"] < prompts(frame)["left"], "the countdown stands still")
    hold(log)
    window.click("composer-prompt/once")
    frame = receipt(window, "Approved", "Write to AGENTS.md")  # with the gateway yet to say a word
    require(prompts(frame)["answering"] and not prompts(frame)["open"], "Approve waited for the gateway")
    release(log)
    window.wait(lambda f: not prompts(f)["answering"], "the approval did not land")
    shot(window, out, f"approved-{look}")
    window.wait(lambda f: prompts(f)["receipt"] is None, "the receipt never left")

    ask(window, "Clear the old caches", "Run this command?")
    shot(window, out, f"pending-command-{look}")
    window.resize("narrow")
    shot(window, out, f"pending-command-narrow-{look}")
    window.resize("wide")
    window.click("composer-prompt/deny")
    window.wait(lambda f: (prompts(f)["receipt"] or [None])[0] == "Denied", "no denied receipt")
    shot(window, out, f"denied-{look}")

    ask(window, "Rename the module", "Write to CLAUDE.md?")
    window.wait(lambda f: prompts(f)["missed"] == "Write to CLAUDE.md" and not f["state"]["running"],
                "the approval did not say it timed out")
    shot(window, out, f"timed-out-{look}")
    window.click("composer-prompt/ask-again")
    window.wait(lambda f: prompts(f)["open"] == ["Write to CLAUDE.md?"] and prompts(f)["missed"] is None,
                "Ask again did not bring the approval back")
    window.click("composer-prompt/once")
    receipt(window, "Approved", "Write to CLAUDE.md")
    ask(window, "Rename the module", "Write to CLAUDE.md?")
    window.wait(lambda f: prompts(f)["missed"] and not f["state"]["running"], "the second approval did not time out")
    window.click("composer-prompt/dismiss")
    window.wait(lambda f: prompts(f)["missed"] is None, "Dismiss left the notice")

    ask(window, "Name the release", "Which name should the spring release carry?")
    shot(window, out, f"question-{look}")
    window.click("composer-prompt/Crocus")
    ask(window, "Draft the invitation", "Who is the invitation for?")
    shot(window, out, f"question-typed-{look}")
    window.click("composer-prompt-skip")
    window.wait(lambda f: not prompts(f)["open"] and not f["state"]["running"], "Skip did not settle the question")


def check_slow(window, out, log):
    """A gateway seconds behind: one click answers at once and once, and a lost answer comes back."""
    question = "Which name should the spring release carry?"
    ask(window, "Name the release", question)
    before = sent(log)
    hold(log)
    double_click(window, "composer-prompt/Crocus")
    receipt(window, "Answered", "Crocus")
    shot(window, out, "slow-answered", 0)
    stale = log.with_name("approvals-stale-read")
    stale.unlink(missing_ok=True)
    log.with_name("approvals-gap").touch()
    stays(window, lambda f: not prompts(f)["open"], "a snapshot from before the answer brought the question back", 3)
    require(stale.exists(), "the chat did not re-read itself while the answer was out")
    require(sent(log) == before + 1, f"a double click sent {sent(log) - before} answers")
    release(log, lost=True)
    window.wait(lambda f: prompts(f)["open"] == [question] and prompts(f)["failed"] == "Crocus"
                and prompts(f)["receipt"] is None and "composer-prompt-retry" in f["anchors"],
                "the lost answer did not bring its question back")
    shot(window, out, "slow-lost")
    window.click("composer-prompt-retry")
    receipt(window, "Answered", "Crocus")
    window.wait(lambda f: not prompts(f)["answering"] and not f["state"]["running"], "the retry did not land")
    require(sent(log) == before + 2, "the retry did not go out once")

    ask(window, "Draft the invitation", "Who is the invitation for?")
    hold(log)
    window.click("composer-prompt-field")
    window.ids.type_ascii("The whole team")
    window.ids.key("Return")
    receipt(window, "Answered", "The whole team")
    release(log, lost=True)
    window.wait(lambda f: prompts(f)["failed"] == "The whole team", "the typed answer was lost")
    shot(window, out, "slow-lost-typed")
    window.click("composer-prompt-retry")
    window.wait(lambda f: not prompts(f)["open"] and not f["state"]["running"], "the typed retry did not land")


def check_keys(window, out):
    """Shift+Tab from the composer reaches the buttons; Enter presses the one with the ring."""
    ask(window, "Tidy the agent notes", "Write to AGENTS.md?")
    for _ in range(2):  # past Deny
        window.ids.key("Tab", "Shift_L")
        time.sleep(0.15)
    shot(window, out, "keyboard-focus-dark")
    window.ids.key("Return")
    frame = receipt(window, "Approved", "Write to AGENTS.md")
    window.ids.type_ascii("Back in the composer")
    window.state(draft="Back in the composer")
    require(frame["state"]["session"], "the chat went away")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")


LABELS = {"ap-notes": "Approval", "ap-build": "Approval", "ap-release": "Question", "ap-caches": "Approval timed out", "ap-docs": "Stopped",
          "ap-summary": None}


def rows(frame):
    return {row["key"]: row for group in frame["state"]["oracle"]["panel"]["groups"]
            for project in group["projects"] for row in project["rows"]}


def check_lists(window, out, look):
    window.click("noah-home")
    frame = window.wait(lambda f: f["state"]["oracle"]["view"] and f["state"]["oracle"]["paneProgress"] == 1
                        and "attention-row:ap-docs" in f["anchors"], "Oracle did not open with its panel")
    require({key: row["waiting"] for key, row in rows(frame).items()} == LABELS, f"labels: {rows(frame)}")
    for key, label in LABELS.items():
        require((f"attention-waiting:{key}" in frame["anchors"]) == bool(label), f"{key} is not labelled {label}")
    require("attention-command:ap-build" in frame["anchors"] and "attention-command:ap-notes" not in frame["anchors"],
            "the described command is not shown")
    shot(window, out, f"needs-you-oracle-{look}")
    window.click("projects-menu")
    window.click("projects-menu-item:Gimme")
    frame = window.wait(lambda f: f["state"]["board"]["open"] and f["state"]["board"]["settled"]
                        and "board-card-waiting:att-ap-notes" in f["anchors"], "the board did not label its cards")
    require("board-card-waiting:att-ap-summary" not in frame["anchors"], "finished work is labelled as waiting")
    shot(window, out, f"needs-you-board-{look}")
    window.click("projects-menu")
    for _ in range(3):
        if not window.read()["state"]["board"]["open"]:
            break
        window.ids.key("Escape")
        time.sleep(0.5)


APPROVALS_TAB = "settings-tab-8"


def settings(frame):
    return frame["state"]["approvalSettings"]


def open_settings(window):
    window.click("rail-settings" if "rail-settings" in window.read()["anchors"] else "sidebar-settings")
    window.click(APPROVALS_TAB)
    return window.wait(lambda f: f["state"]["settingsTab"] == 8 and not settings(f)["pending"]
                       and "approvals-headline" in f["anchors"], "the Approvals tab did not load")


def close_settings(window):
    window.ids.key("Escape")
    window.wait(lambda f: f["state"]["overlay"] != "appearance", "Settings did not close")


def check_settings(window, out, log, look):
    fault = log.with_name("approvals-settings")
    frame = open_settings(window)
    first = settings(frame)
    require(first["mode"] == "off" and "approvals-protected" in frame["anchors"], f"not auto-approve: {first}")
    shot(window, out, f"settings-auto-approve-{look}")
    window.click("approval-mode-manual")
    window.wait(lambda f: settings(f)["mode"] == "manual" and not settings(f)["saving"], "Manual was not saved")
    window.click("approval-wait-5-min")
    window.wait(lambda f: settings(f)["wait"] == 300 and not settings(f)["pending"], "5 minutes was not saved")
    shot(window, out, f"settings-manual-{look}")
    window.click("approval-mode-smart")
    window.wait(lambda f: settings(f)["mode"] == "smart" and not settings(f)["saving"], "Smart was not saved")
    if look == "dark":
        fault.write_text("refuse")
        window.click("approval-revoke-0")
        window.wait(lambda f: settings(f)["failed"] and "approvals-reload" in f["anchors"], "no error for a refused edit")
        shot(window, out, "settings-refused-dark")
        fault.unlink()
        window.click("approvals-reload")
        window.wait(lambda f: len(settings(f)["allowed"]) == 2 and not settings(f)["failed"], "Try again did not remove it")
        while settings(window.read())["allowed"]:
            count = len(settings(window.read())["allowed"])
            window.click("approval-revoke-0")
            window.wait(lambda f: len(settings(f)["allowed"]) < count and not settings(f)["pending"], "Remove did nothing")
        require("approvals-allowed-empty" in window.read()["anchors"], "no empty state")
        window.resize("narrow")
        shot(window, out, "settings-smart-empty-dark")
        window.resize("wide")
    window.click("approval-mode-off")
    window.wait(lambda f: settings(f)["mode"] == "off" and not settings(f)["saving"], "Off was not saved")
    window.click("approval-wait-1-min")
    window.wait(lambda f: settings(f)["wait"] == 60, "1 minute was not saved")
    window.click("settings-tab-1")  # the arrow keys follow the order on screen: Chats, Approvals, Status bar
    window.ids.key("Down")
    window.state(settingsTab=8)
    window.ids.key("Down")
    window.state(settingsTab=2)
    close_settings(window)


def check_older_gateway(window, out, log):
    """A gateway without `approvals.settings`: the mode still works, and nothing else is claimed."""
    fault = log.with_name("approvals-settings")
    fault.write_text("older")
    frame = open_settings(window)
    window.wait(lambda f: settings(f)["older"], "the missing method was not noticed")
    shot(window, out, "settings-older-gateway-light")
    require("approval-mode-off" in frame["anchors"], "an older gateway lost its mode")
    fault.unlink()
    close_settings(window)


def check_ask_again(window, out):
    """The timed-out row brings its approval back from the list."""
    window.click("noah-home")
    window.click("attention-ask-again:ap-caches")
    window.wait(lambda f: "ap-caches" not in rows(f), "Ask again left the row in Needs You")


def journey(window, out, log):
    from oracle_attention_acceptance import Diagnosed
    from shell_acceptance import set_appearance
    window.wait = Diagnosed(window, out)
    window.resize("wide")
    part = os.environ.get("PARITY_APPROVALS_PART")
    for look in ("dark", "light"):
        set_appearance(window, look.title(), False)
        if part != "settings":
            check_chat(window, out, log, look)
            if look == "dark":
                check_keys(window, out)
                check_slow(window, out, log)
            check_lists(window, out, look)
        if part != "chats":
            check_settings(window, out, log, look)
        if part != "settings":
            window.click("new-chat")
    if part != "settings":
        check_ask_again(window, out)
    if part != "chats":
        check_older_gateway(window, out, log)
    window.png(out / "shell-quota-refreshed.png")
    print("Approvals journey passed", flush=True)
