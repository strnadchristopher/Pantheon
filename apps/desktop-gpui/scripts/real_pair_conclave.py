"""Real-pair step: Conclave, the second view of the main agent's session (``real_pair_acceptance.py``).

*pair* is the running journey module: its gateway connection, waits, typing and screenshots."""
import os
import time
import uuid
from pathlib import Path


def conclave(j, check, pair):
    """The main agent's traffic with other agents is a second view of its one session: messages, replies and
    the user's words typed there stay out of the main chat, and only an approval asks for the user."""
    b, w = j.backend, j.window
    folder = Path(os.environ["HOME"]) / "GitHub" / "Courier"
    folder.mkdir(parents=True, exist_ok=True)
    pid = pair.gw("projects.create", name="Courier", folders=[str(folder)])["project"]["id"]
    card = pair.gw("projects.board.save", project_id=pid, id="Courier", body="Build the courier")["card"]
    pair.gw("projects.board.act", project_id=pid, id="Courier", action="triage", revision=card["revision"])
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        card, = pair.gw("projects.board.list", project_id=pid)["cards"]
        if card["session_id"] and card["status"] not in ("todo", "triage", "running"):
            break
        time.sleep(0.5)
    peer, agent = card["session_id"], card["agent_name"]
    w = j.restart()
    w.click("noah-home")
    home = pair.wait(w, lambda f: f["state"]["home"] and f["state"]["session"], "the main agent did not open")["state"]["session"]
    check("Conclave is under the main agent", "conclave-home" in w.read()["anchors"])

    def words(frame=None):
        return " | ".join(text for _, text in (frame or w.read())["state"]["messages"])

    def holds(*parts):
        return pair.soft_wait(w, lambda f: not f["state"]["running"] and all(part in words(f) for part in parts), 60) is not None

    def needs_you():
        return {group["key"]: group for group in pair.gw("home.attention")["groups"]}["needs_you"]

    def message(to, text):
        return [["desktop_project", {"action": "message", "name": to, "text": text}]]

    def links(prefix, label):
        return [name for name, a in w.read()["anchors"].items()
                if name.startswith(prefix) and label in ((a.get("ax") or {}).get("name") or "")]

    risky = j.out / "tmp" / "conclave-risky"
    risky.mkdir(parents=True, exist_ok=True)
    b.set_control("model.json", [
        {"when": "START-REPORT", "calls": message(home, "PEER-REPORT the parser is done"), "reply": "Reported."},
        {"when": "PEER-REPORT", "reply": "HOME-ANSWER noted, carry on."},
        {"when": "main-hello", "reply": "MAIN-REPLY hello to you."},
        {"when": "main-tell", "calls": message(peer, "HOME-ORDER ship it"), "reply": "MAIN-TOLD the courier knows."},
        {"when": "HOME-ORDER", "reply": "Shipping."},
        {"when": "conclave-ask", "reply": "CONCLAVE-REPLY all is well."},
        {"when": "conclave-wait", "reply": "WAITED-CONCLAVE done."},
        {"when": "main-wait", "reply": "WAITED-MAIN done."},
        {"when": "START-RISK", "calls": message(home, "PEER-RISK clean the folder"), "reply": "Asked."},
        {"when": "PEER-RISK", "calls": [["terminal", {"command": f"rm -rf {risky}"}]], "reply": "RISK-REPLY settled."}])
    pair.send(w, "main-hello")
    pair.gw("prompt.submit", session_id=peer, input_id=str(uuid.uuid4()), text="START-REPORT")
    deadline = time.monotonic() + 60
    while b.chat_to("PEER-REPORT") is None and time.monotonic() < deadline:
        time.sleep(0.3)
    pair.soft_wait(w, lambda f: not f["state"]["running"], 30)
    time.sleep(2)
    check("the main chat keeps the user's words", holds("main-hello", "MAIN-REPLY"), words())
    check("the main chat does not show the agent's report or its answer",
          "PEER-REPORT" not in words() and "HOME-ANSWER" not in words(), words())
    pair.shot(w, j.out, "conclave-main", settle=1)
    w.click("conclave-home")
    check("Conclave shows the report and the answer, live", holds("PEER-REPORT", "HOME-ANSWER"), words())
    check("and not the main chat", "main-hello" not in words() and "MAIN-REPLY" not in words(), words())
    check("it is the same session", w.read()["state"]["session"] == home, w.read()["state"]["session"])
    check("the sender is named above its message", bool(links("conclave-", agent)),
          sorted(k for k in w.read()["anchors"] if "conclave" in k))
    pair.shot(w, j.out, "conclave-view", settle=1)

    pair.type_into_draft(w, "conclave-ask")
    pair.press_send(w, "conclave-ask")
    check("words typed in Conclave are answered there", holds("conclave-ask", "CONCLAVE-REPLY"), words())
    w.click("noah-home")
    check("and are not in the main chat", holds("MAIN-REPLY") and "conclave-ask" not in words()
          and "CONCLAVE-REPLY" not in words(), words())
    pair.send(w, "main-tell")
    check("a main turn that messages an agent answers in the main chat", holds("MAIN-TOLD"), words())
    w.click("conclave-home")
    sent = pair.soft_wait(w, lambda f: any(k.startswith("conclave-recipient/") for k in f["anchors"]), 15)
    check("the message it sent is in Conclave", sent is not None and "MAIN-TOLD" not in words(),
          sorted(k for k in w.read()["anchors"] if "conclave" in k))
    pair.shot(w, j.out, "conclave-sent", settle=1)
    notices = w.read()["state"]["notices"]
    # The board's own "project request finished" notice for the Courier card is not agent traffic.
    check("agent traffic showed no notification", not notices["system"]
          and all(toast["title"].startswith("Done: Courier /") for toast in notices["toasts"]), notices)
    check("agent traffic asks nothing of the user", needs_you()["count"] == 0, needs_you())

    names = links("conclave-", agent)
    if names:
        w.click(names[-1])
        check("the agent's name opens its thread", pair.soft_wait(w, lambda f: f["state"]["session"] == peer) is not None,
              w.read()["state"]["session"])
    b.stop()
    b.start()
    w = j.restart()
    w.click("noah-home")
    check("after a restart the main chat is the same", holds("MAIN-REPLY", "MAIN-TOLD") and not any(
        part in words() for part in ("PEER-REPORT", "HOME-ANSWER", "conclave-ask", "CONCLAVE-REPLY")), words())
    w.click("conclave-home")
    check("and so is Conclave", holds("PEER-REPORT", "HOME-ANSWER", "conclave-ask", "CONCLAVE-REPLY")
          and "MAIN-REPLY" not in words(), words())
    pair.shot(w, j.out, "conclave-reloaded", settle=1)

    def waiting(text):
        """The gateway's own entry for *text* while its turn has begun and no row holds it yet."""
        snap = pair.gw("session.resume", session_id=home)
        stored = any(text in str(row.get("text")) for row in snap.get("messages") or [])
        return next((p for p in snap["pending"] if p["text"] == text and p["status"] == "started" and not stored), None)

    for text, own, other, ready, settled, view in (
            ("conclave-wait", "conclave-home", "noah-home", "HOME-ANSWER", "MAIN-REPLY", "conclave"),
            ("main-wait", "noah-home", "conclave-home", "MAIN-REPLY", "HOME-ANSWER", "main")):
        b.set_control("hold-store.json", text)
        w.click(own)
        holds(ready)  # typing before the view has switched loses the composer's focus
        pair.type_into_draft(w, text)
        pair.press_send(w, text)
        deadline = time.monotonic() + 30
        while waiting(text) is None and time.monotonic() < deadline:
            time.sleep(0.3)
        w = j.restart()
        w.click(other)
        loaded = pair.soft_wait(w, lambda f, settled=settled: settled in words(f), 30) is not None
        time.sleep(2)
        shown = words()
        pair.shot(w, j.out, f"{text}-other-view", settle=0.5)
        w.click(own)
        kept = pair.soft_wait(w, lambda f, text=text: words(f).count(text) == 1, 15) is not None
        pair.shot(w, j.out, f"{text}-own-view", settle=0.5)
        entry = waiting(text)  # still unstored, so both views were read inside the window
        check(f"{text}: refreshed before it was stored", entry is not None and entry["audience"] == view, entry)
        check(f"{text}: does not show in the other view", loaded and text not in shown, shown)
        check(f"{text}: stays in its own view", kept, words())
        b.set_control("hold-store.json", None)
        check(f"{text}: is answered there, shown once", holds(f"WAITED-{view.upper()}")
              and words().count(text) == 1, words())

    pair.gw("prompt.submit", session_id=peer, input_id=str(uuid.uuid4()), text="START-RISK")
    deadline = time.monotonic() + 60
    while not needs_you()["count"] and time.monotonic() < deadline:
        time.sleep(0.5)
    group = needs_you()
    asks = [row for project in group["projects"] for row in project["rows"]]
    check("an approval in a Conclave turn reaches Needs You, alone", group["count"] == 1 and asks
          and (asks[0]["ask"] or {}).get("kind") == "approval" and asks[0]["session_id"] == home, group)
    pair.shot(w, j.out, "conclave-approval", settle=1, park=False)
    w.click("noah-home")
    pair.shot(w, j.out, "conclave-approval-main", settle=1, park=False)
    if asks and asks[0]["ask"]:
        ask = asks[0]["ask"]
        pair.gw("home.attention.answer", session_id=home, execution_generation=ask["execution_generation"],
           prompt_id=ask["prompt_id"], kind="approval", choice="deny")
        deadline = time.monotonic() + 30
        while needs_you()["count"] and time.monotonic() < deadline:
            time.sleep(0.5)
        check("the answer clears it, and the refused command did not run", needs_you()["count"] == 0 and risky.is_dir(),
              needs_you())
    b.set_control("model.json", {})
