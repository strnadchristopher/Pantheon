"""The real-pair step for Send: it always takes the message, and each is delivered once, in order."""

import os
import queue
import signal
import time
from pathlib import Path


def always_send(j, check, pair):
    """Send always takes the message. A running turn, a chat still being created, a dropped gateway and
    a quit each leave it waiting, and it is saved once, in the order it was written."""
    w, b = j.window, j.backend

    def user_rows(sid):
        snapshot = pair.gw("session.resume", session_id=sid, display_projection=False)
        return [pair._row_text(m).strip() for m in snapshot.get("messages", []) if m.get("role") == "user"]

    def waiting(w):
        return sum(tab["outbox"] for tab in w.read()["state"]["navigationTabs"])

    def arrived(w, sid, texts, how, seconds=120):
        deadline = time.monotonic() + seconds
        saved = []
        while time.monotonic() < deadline:
            try:
                saved = [row for row in user_rows(sid) if row in texts]
            except (RuntimeError, queue.Empty, OSError):
                saved = []
            if len(saved) >= len(texts) and not w.read()["state"]["running"] and not waiting(w):
                break
            time.sleep(0.5)
        time.sleep(4)  # a late second copy would land here
        saved = [row for row in user_rows(sid) if row in texts]
        frame = w.read()
        shown = [body for role, body in frame["state"]["messages"] if role == "user" and body in texts]
        check(f"{how}: each saved once, in order", saved == texts, saved)
        check(f"{how}: each shown once, in order", shown == texts, shown)
        check(f"{how}: nothing left waiting", not waiting(w), frame["state"]["navigationTabs"])
        pair.shot(w, j.out, "always-send-" + how.replace(" ", "-"))

    def slow_turn(w, text):
        pair.type_into_draft(w, text)
        pair.press_send(w, text)
        w.wait(lambda f: f["state"]["running"], "the slow turn did not start")

    def write_all(w, texts):
        for text in texts:
            pair.type_into_draft(w, text)
            pair.press_send(w, text)

    # Written back to back into a chat that does not exist yet: the create and the first send are open.
    pair.new_chat(w)
    texts = [f"fresh chat message {n}" for n in range(1, 5)]
    write_all(w, texts)
    sid = pair.wait(w, lambda f: f["state"]["session"], "the chat was not created", 40)["state"]["session"]
    arrived(w, sid, texts, "new chat")

    slow_turn(w, "please take your time with the busy turn")
    texts = [f"busy chat message {n}" for n in range(1, 5)]
    write_all(w, texts)
    arrived(w, sid, texts, "busy turn")

    texts = [f"dropped chat message {n}" for n in range(1, 5)]
    b.signal(signal.SIGSTOP)
    write_all(w, texts[:2])
    pair.drop_connection(w)
    write_all(w, texts[2:])
    pair.shot(w, j.out, "always-send-dropped-waiting")
    b.signal(signal.SIGCONT)
    arrived(w, sid, texts, "gateway dropped mid-queue")

    texts = [f"quit chat message {n}" for n in range(1, 4)]
    b.signal(signal.SIGSTOP)
    write_all(w, texts)
    time.sleep(1)
    check("quit: the messages are waiting", waiting(w) >= 2, waiting(w))
    w.proc.kill()
    w.proc.wait(timeout=10)
    b.signal(signal.SIGCONT)
    w = j.restart()
    if w.read()["state"]["session"] != sid:
        pair.open_chat(w, sid)
    arrived(w, sid, texts, "app quit with a queue")

    # A `/skill` that waited is still expanded, though the reopened app has not listed any skills.
    texts = ["skill chat message 1", "/real-pair-demo held skill", "skill chat message 3"]
    pair.type_into_draft(w, "/real-pair-d")
    pair.wait(w, lambda f: "real-pair-demo" in f["state"]["slashSkills"], "the skills were not listed", 15)
    for _ in "/real-pair-d":  # simulated Ctrl is lost on this display, so no Ctrl+A
        w.ids.key("BackSpace")
    w.state(draft="")
    b.signal(signal.SIGSTOP)
    write_all(w, texts)
    time.sleep(1)
    w.proc.kill()
    w.proc.wait(timeout=10)
    b.signal(signal.SIGCONT)
    w = j.restart()
    if w.read()["state"]["session"] != sid:
        pair.open_chat(w, sid)
    pair.wait(w, lambda f: not f["state"]["running"] and not waiting(w) and b.chat_to(texts[2]),
              "the held skill's queue did not empty", 120)
    chat = b.chat_to("held skill")
    check("a held skill reaches the model expanded", chat and "REAL_PAIR_SKILL_BODY" in chat["last_user"],
          chat and chat["last_user"][:300])
    order = [next((i for i, c in enumerate(b.model_calls()) if text in c["last_user"]), None)
             for text in (texts[0], "held skill", texts[2])]
    check("a held skill keeps its place", None not in order and order == sorted(order), order)

    w.click("noah-home")
    home = pair.wait(w, lambda f: f["state"]["home"] and f["state"]["session"] not in (None, sid)
                and f["state"]["oracle"]["paneProgress"] == 1, "Home did not open", 40)["state"]["session"]
    time.sleep(1)  # its panel has slid in; the composer stays where it is from here
    slow_turn(w, "please take your time with the home turn")
    texts = [f"home message {n}" for n in range(1, 4)]
    write_all(w, texts)
    arrived(w, home, texts, "Home while busy")

    folder = Path(os.environ["HOME"]) / "GitHub" / "always-send"
    folder.mkdir(parents=True, exist_ok=True)
    pid = pair.gw("projects.create", name="Sendable", folders=[str(folder)], primary_path=str(folder))["project"]["id"]
    manager = pair.gw("projects.manager.resolve", project_id=pid)["session_id"]
    w = j.restart()  # a project another client made is read when the app opens
    w.click("projects-menu")
    w.click("projects-menu-item:Sendable")
    w.wait(lambda f: "pm-stage" in f["anchors"] and f["state"]["session"] == manager, "the project did not open")
    time.sleep(1.5)  # the project pane slides in
    slow_turn(w, "please take your time with the manager turn")
    texts = [f"manager message {n}" for n in range(1, 4)]
    write_all(w, texts)
    arrived(w, manager, texts, "Project Manager while busy")
