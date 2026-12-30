"""Drag a synthetic sidebar row and a neighboring chat header with XTest."""
import json
import time

import avatar_acceptance
from parity_driver import apply_rect, require
from session_canvas_acceptance import open_chat


def shot(window, out, name, *, dragging=False):
    path = out / f"session-ref-{name}.png"
    if not dragging:
        window.ids.move(0, 0)
    time.sleep(.4)
    frame = window.read()
    window.png(path)
    path.with_suffix(".json").write_text(json.dumps(frame, indent=2), encoding="utf-8")


def drag(window, out, start, end, name):
    """Press at `start`, travel to `end` in steps, capture mid-drop, release."""
    window.ids.move_in_client(window.window, round(start[0]), round(start[1]))
    window.ids.button(True)
    try:
        time.sleep(.1)
        steps = 12
        for i in range(1, steps + 1):
            x = start[0] + (end[0] - start[0]) * i / steps
            y = start[1] + (end[1] - start[1]) * i / steps
            window.ids.move_in_client(window.window, round(x), round(y))
            time.sleep(.03)
        shot(window, out, f"dragging-{name}", dragging=True)
    finally:
        window.ids.button(False)


def rows(frame):
    anchors = frame["anchors"]
    if "sidebar" not in anchors:
        return []
    _, sidebar_top, _, sidebar_bottom = apply_rect(anchors["sidebar"])
    visible = []
    for name, anchor in anchors.items():
        # Gwen's running chat (see `agent_names`) sorts first and has its own title.
        if name.startswith("stored:synthetic-") and name != "stored:synthetic-081":
            _, top, _, bottom = apply_rect(anchor)
            if sidebar_top <= top and bottom <= sidebar_bottom:
                visible.append((top, name.removeprefix("stored:")))
    return [session for _, session in sorted(visible)]


def centre(anchor):
    left, top, right, bottom = apply_rect(anchor)
    return (left + right) / 2, (top + bottom) / 2


def journey(window, out, _log):
    window.runner.contract["viewports"]["session-ref"] = [1600, 1200]
    window.resize("session-ref")
    initial = window.wait(lambda f: len(rows(f)) >= 3, "three fixture rows did not paint")
    source, target, row = rows(initial)[:3]
    blank = None
    if initial["state"]["session"] is None:
        blank = next((name for name in initial["anchors"] if name.startswith("tile-close-")), None)
    open_chat(window, source)
    if blank is not None:
        # Opening a chat from the sidebar replaces the sole empty tab.
        frame = window.state(session=source, tabs=1)
        require(blank not in frame["anchors"], "opening a chat kept the empty tab")
    window.click("layout-columns")
    window.state(layout="columns")
    open_chat(window, target)

    frame = open_chat(window, source)
    source_x, _ = centre(frame["anchors"]["draft"])
    source_header = next(
        name for name, anchor in frame["anchors"].items()
        if name.startswith("chat-header/") and apply_rect(anchor)[0] <= source_x < apply_rect(anchor)[2]
    )

    open_chat(window, target)
    window.click("draft")
    window.state(draftFocused=True)
    prefix, suffix = "compare with", " details"
    window.ids.type_ascii(prefix + suffix)
    window.state(draft=prefix + suffix)
    for _ in suffix:
        window.ids.key("Left")
    frame = window.state(draftSelectionBytes=[len(prefix)] * 2)
    left, top, _, bottom = apply_rect(frame["anchors"][f"stored:{row}"])
    drag(window, out, (left + 40, (top + bottom) / 2), centre(frame["anchors"]["draft"]), "row")
    frame = window.wait(lambda f: len(f["state"]["composerAttachments"]) == 1,
                        "dragging the sidebar row did not create a chip")
    chips = frame["state"]["composerAttachments"]
    require(chips[0]["name"] == f"Synthetic chat {row.split('-')[-1]}" and chips[0]["ready"],
            f"the row chip did not show the session name: {chips}")
    window.state(session=target, draft=prefix + suffix, draftFocused=True, draftSelectionBytes=[len(prefix)] * 2)
    shot(window, out, "dropped-row")

    start = centre(frame["anchors"][source_header])
    end = centre(frame["anchors"]["draft"])
    require(abs(start[0] - end[0]) > 100, "source and target must be in separate columns")
    drag(window, out, start, end, "header")
    frame = window.wait(lambda f: len(f["state"]["composerAttachments"]) == 2,
                        "dragging the chat header did not create a chip")
    source_title = "Release assets" if source == "synthetic-096" else f"Synthetic chat {source.split('-')[-1]}"
    require(frame["state"]["composerAttachments"][-1]["name"] == source_title,
            f"the header chip did not show {source_title}: {frame['state']['composerAttachments']}")
    window.state(session=target, draft=prefix + suffix, draftFocused=True)
    shot(window, out, "dropped-header")
    send_and_edit(window, out, prefix + suffix, row)
    transcript_links(window, out)
    agent_names(window, out)
    agent_messages(window, out)
    print("Session reference drag acceptance passed", flush=True)


def remove_chip(window, chip):
    window.click(f"composer-attachment-remove/{chip['tile']}-{chip['id']}")
    return window.wait(lambda f: all(c["id"] != chip["id"] for c in f["state"]["composerAttachments"]),
                       "the removed chip is still on the composer")


def drop_sidebar_row(window, out, name):
    """In Oracle and the Project Manager too, a chat dropped on the composer is a named chip."""
    def ordinary(frame):
        _, top, _, bottom = apply_rect(frame["anchors"]["sidebar"])
        head = frame["anchors"].get("sidebar-search")
        top = apply_rect(head)[3] if head else top
        return [n for n, a in frame["anchors"].items() if n.startswith("stored:")
                and top <= apply_rect(a)[1] and apply_rect(a)[3] <= bottom]

    frame = window.wait(ordinary, "no stored chat is visible in the sidebar")
    before = frame["state"]
    require(not before["composerAttachments"], "the composer already holds a chip")
    row = ordinary(frame)[0]
    left, top, _, bottom = apply_rect(frame["anchors"][row])
    drag(window, out, (left + 40, (top + bottom) / 2), centre(frame["anchors"]["draft"]), name)
    frame = window.wait(lambda f: len(f["state"]["composerAttachments"]) == 1, f"{name}: the drop made no chip")
    chip = frame["state"]["composerAttachments"][0]
    require(chip["ready"] and chip["name"].strip() and "@session:" not in chip["name"]
            and row.removeprefix("stored:") not in chip["name"], f"{name}: the chip is not a name: {chip}")
    require(frame["state"]["draft"] == before["draft"] and frame["state"]["session"] == before["session"],
            f"{name}: the drop changed the draft or the chat")
    shot(window, out, f"dropped-{name}")
    remove_chip(window, chip)


def send_and_edit(window, out, text, kept):
    """A deleted chip is not sent, a kept one is sent as its exact reference, and editing the
    sent message shows the chip again instead of the reference."""
    frame = remove_chip(window, window.read()["state"]["composerAttachments"][-1])
    require(frame["state"]["draft"] == text, "deleting a chip changed the text")
    title = frame["state"]["composerAttachments"][0]["name"]

    def asked(frame):
        return [(ix, said) for ix, (role, said) in enumerate(frame["state"]["messages"]) if role == "user"]

    def settled(frame, said):
        state = frame["state"]
        return (not state["running"] and not state["refreshing"] and not state["draft"]
                and not state["composerAttachments"] and state["messages"][-1][0] == "assistant"
                and asked(frame)[-1][1] in said)

    def sent(words):
        return [f"{words}\n\n@session:{at}{kept}" for at in ("", "default/")]

    window.click("draft")
    window.ids.key("Return")
    frame = window.wait(lambda f: settled(f, sent(text)), "the message did not carry the exact reference")
    count = len(asked(frame))
    window.click(f"message-edit/{asked(frame)[-1][0]}")
    frame = window.wait(lambda f: f["state"]["draft"] == text and len(f["state"]["composerAttachments"]) == 1,
                        "editing the message did not bring its words and chip back")
    require(frame["state"]["composerAttachments"][0]["name"] == title,
            f"the edited chip lost its name: {frame['state']['composerAttachments']}")
    shot(window, out, "edited-message")
    window.ids.key("End")
    window.ids.type_ascii(" again")
    window.state(draft=text + " again")
    window.ids.key("Return")
    frame = window.wait(lambda f: settled(f, sent(text + " again")), "the edited message lost its reference")
    require(len(asked(frame)) == count, "the edit was added instead of replacing the message")
    print("Session reference send and edit ok", flush=True)


LINKS = "fixture-session-links"
TITLE = "Root-cause the Dec 15 gateway outage and harden rollback and cutover"


def transcript_links(window, out):
    """A reply's `@session:` tokens read as titles; clicking one opens that chat."""
    window.click(f"stored:{LINKS}", from_edge=(18, 18))
    window.state(session=LINKS, refreshing=False)

    def painted(frame):
        texts = [a.get("text") or {} for n, a in frame["anchors"].items() if n.startswith("transcript-text/")]
        values = [t.get("value", "") for t in texts]
        return values if any(TITLE in v for v in values) and "session-link/synthetic-005" in frame["anchors"] and "session-link/synthetic-004" in frame["anchors"] else None

    frame = window.wait(painted, "session reference titles did not paint")
    values = painted(frame)
    body = "\n".join(values)
    require(body.count(TITLE) == 2, f"both references to synthetic-005 show its title: {body!r}")
    require("Synthetic chat 090" in body, f"the loaded chat shows its title: {body!r}")
    require("@session:default/synthetic-005" not in body and "@session:synthetic-005" not in body,
            "the raw id is gone")
    require(f"{TITLE}, then" in body and f"({TITLE})." in body, "punctuation around a reference is kept")
    require("session-link/synthetic-004" in frame["anchors"] and "Archived cutover notes" in body,
            f"an archived chat is still a link: {body!r}")
    require("Session unavailable;" in body and body.count("Session unavailable") == 1 and "Session in work." in body, "dead references read as quiet text")
    require("`@session:default/synthetic-007`" in body or "@session:default/synthetic-007" in body,
            "a reference in code stays literal")
    for dead in ("missing-404", "synthetic-006", "synthetic-007"):
        require(f"session-link/{dead}" not in frame["anchors"], f"{dead} is not a link")
    lines = [name for name in frame["anchors"] if name.startswith("chat-line/")]
    require(not lines, f"a message about several chats names none above it: {lines}")
    shot(window, out, "transcript-links")
    from shared_home_acceptance import reveal_in_transcript
    reveal_in_transcript(window, "session-link/synthetic-005")
    left, top, right, bottom = apply_rect(window.read()["anchors"]["session-link/synthetic-005"])
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    time.sleep(.3)
    window.png(out / "session-ref-transcript-link-hover.png")
    window.ids.button(True)
    time.sleep(.05)
    window.ids.button(False)
    window.state(session="synthetic-005")
    shot(window, out, "transcript-link-opened")
    print("Session reference transcript links ok", flush=True)


def agent_messages(window, out):
    """A message another agent sent names that agent, drops the preface and opens its thread."""
    from shared_home_acceptance import reveal_in_transcript

    def sender(frame, ix):
        return (frame["anchors"].get(f"agent-message/{ix}") or {}).get("text")

    window.state(session="synthetic-081", refreshing=False)
    try:
        frame = window.wait(lambda f: "transcript-message/8" in f["anchors"], "the last message did not paint")
    except Exception:
        shot(window, out, "agent-messages-missing")
        print("painted:", sorted(n for n in window.read()["anchors"] if "message" in n), flush=True)
        raise
    require(sender(frame, 8) is None, "the person's own message was given to an agent")
    # The pane is short and paints only the rows in view, so each message is scrolled to.
    reveal_in_transcript(window, "agent-message/4")
    require(sender(window.read(), 4)["sender"] == "Iris", f"wrong sender: {sender(window.read(), 4)}")
    shot(window, out, "agent-messages-received")
    reveal_in_transcript(window, "agent-message-sent/synthetic-082", unpainted_wheel=5)
    told = (window.read()["anchors"].get("agent-message-sent/synthetic-082") or {}).get("text")
    require(told and (told["to"], told["project"]) == ("Iris", "Elsewhere") and told["text"].startswith("Line 12 was mine"),
            f"the message this agent sent does not name its recipient: {told}")
    shot(window, out, "agent-messages")
    window.click("agent-message-sent/synthetic-082")
    window.state(session="synthetic-082")
    window.click("stored:synthetic-081", from_edge=(18, 18))
    window.state(session="synthetic-081", refreshing=False)
    reveal_in_transcript(window, "agent-message/2")
    hope = sender(window.read(), 2)
    require(hope["sender"] == "Hope" and hope["text"].startswith("All 14 toolbar icons"),
            f"wrong sender, or the preface is still shown: {hope}")
    shot(window, out, "agent-messages-first")
    window.click("agent-message/2")
    window.state(session="synthetic-080")
    print("Agent messages ok", flush=True)


NAMES = "fixture-agent-names"
MARK = "\u2030"


def toggle_avatars(window, out=None):
    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("setting-agent-avatars")
    if out is not None:
        shot(window, out, "agent-avatars-setting")
    window.ids.key("Escape")
    window.ready()


def agent_names(window, out):
    """An agent's name in chat links to its thread; resting on it shows what it is doing."""
    window.click(f"stored:{NAMES}", from_edge=(18, 18))
    window.state(session=NAMES, refreshing=False)

    def body(frame):
        texts = [a.get("text") or {} for n, a in frame["anchors"].items() if n.startswith("transcript-text/")]
        return "\n".join(t.get("value", "") for t in texts)

    link = "session-link/synthetic-081"
    frame = window.wait(lambda f: link in f["anchors"] and "session-link/synthetic-080" in f["anchors"],
                        "agent names did not become links")
    # The question may be scrolled out of view: count the reply alone.
    text = body(frame).split("What are", 1)[-1].partition("doing?")[2] or body(frame)
    require(text.count(f"{MARK}Gwen") == 3, f"every mention of Gwen is a link: {text!r}")
    require(text.count(f"{MARK}Hope") == 2, f"every mention of Hope is a link: {text!r}")
    require("Hope that helps" in text and f"{MARK}Hope that" not in text, "an ordinary word is not a name")
    require(f"{MARK}Humphrey" not in text, "an agent without a thread is plain text")
    require("docs/Gwen.md" in text, "a file name is not a link")
    shot(window, out, "agent-names")

    # Settings › Appearance › Agent avatars: off, a name is still a link but holds no avatar.
    toggle_avatars(window, out)
    frame = window.wait(lambda f: "Gwen" in body(f) and MARK not in body(f), "avatars did not turn off in chat")
    require(link in frame["anchors"], "a name without its avatar is no longer a link")
    shot(window, out, "agent-names-plain")
    toggle_avatars(window)
    window.wait(lambda f: f"{MARK}Gwen" in body(f), "avatars did not come back")
    avatar_acceptance.journey(window, lambda name: shot(window, out, name), body)
    require(not any(n.startswith("agent-card/") for n in window.read()["anchors"]), "a card shows only on hover")

    x, y = centre(window.read()["anchors"][link])
    window.ids.move_in_client(window.window, round(x), round(y))
    frame = window.wait(lambda f: "agent-card/synthetic-081" in f["anchors"], "resting on a name showed no card")
    card = frame["anchors"]["agent-card/synthetic-081"]["text"]
    require(card == {"name": "Gwen", "title": "Polish the release notes", "status": "Working",
                     "activity": "Running the changelog check"}, f"the card is out of date: {card}")
    time.sleep(.3)
    window.png(out / "session-ref-agent-card.png")
    window.ids.button(True)
    time.sleep(.05)
    window.ids.button(False)
    window.state(session="synthetic-081")
    window.wait(lambda f: not any(n.startswith("agent-card/") for n in f["anchors"]), "the card outlived its chat")
    print("Agent names ok", flush=True)
