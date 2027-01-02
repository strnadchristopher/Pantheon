"""Real-pair step: the person's message is inside its bubble, and its image is a picture, while it waits,
once it is sent and after a restart (``real_pair_acceptance.py``).

*pair* is the running journey module. Every word and picture here is synthetic."""
import subprocess
import sys

import pane_paste_acceptance

PATH = ("/home/synthetic/.hermes/cache/documents/native-inputs/"
        "009ceb84637f42fb52abb7bd8b43ce06ce4fa5fc55e7d0f8e4c5b4d2a3b1c0de/upload_np35ydf3.png")


def paste_image(w, pair, picture):
    """Put *picture* in the composer, from the private display's clipboard."""
    owner = subprocess.Popen([sys.executable, "-B", pane_paste_acceptance.__file__, "--clipboard-png"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    assert owner.stdin is not None and owner.stdout is not None
    owner.stdin.write(picture.read_bytes())
    owner.stdin.close()
    try:
        assert owner.stdout.readline() == b"ready\n", "the private clipboard did not start"
        w.ids.key("v", "Control_L")
        pair.wait(w, lambda f: any(a.startswith("composer-thumbnail/") for a in f["anchors"]), "the image did not paste")
    finally:
        owner.terminate()
        owner.wait(timeout=3)


def shown(frame):
    """The words and pictures the transcript paints."""
    words = [(a.get("text") or {}).get("value") or "" for name, a in frame["anchors"].items()
             if name.startswith("transcript-text/")]
    return words, [name for name in frame["anchors"] if name.startswith("media-")]


def user_bubble(j, check, pair):
    b, w = j.backend, j.window
    b.set_control("model.json", [{"when": "slow one", "reply": "Done with the slow one.", "delay": 12},
                                 {"when": "", "reply": "Seen."}])
    picture = j.out / "synthetic.png"
    pane_paste_acceptance.png(picture)
    w.click("noah-home")
    pair.wait(w, lambda f: f["state"]["home"] and f["state"]["session"], "the main agent did not open")

    def idle(frame, answers):
        rows = frame["state"]["messages"]
        return not frame["state"]["running"] and sum(role == "assistant" for role, _ in rows) >= answers

    def pictured(name, count):
        pair.soft_wait(w, lambda f: len(shown(f)[1]) >= count, 10)
        pair.shot(w, j.out, f"user-bubble-{name}", settle=1)
        words, pictures = shown(w.read())
        check(f"{name}: the images are pictures", len(pictures) >= count, pictures)
        check(f"{name}: no image is shown as its path", not any("@image:" in text for text in words), words)

    pair.send(w, f"Something is wrong with tequila 1.1.0 {PATH}")
    pair.shot(w, j.out, "user-bubble-path", settle=1)

    pair.type_into_draft(w, "Here is the picture of it")
    paste_image(w, pair, picture)
    pair.press_send(w, "Here is the picture of it")
    pair.wait(w, lambda f: idle(f, 2), "no answer to the image", 60)
    pictured("sent", 1)

    pair.type_into_draft(w, "Start the slow one")
    pair.press_send(w, "Start the slow one")
    pair.wait(w, lambda f: f["state"]["running"], "the slow turn did not start")
    pair.type_into_draft(w, "And this one waits its turn")
    paste_image(w, pair, picture)
    pair.press_send(w, "And this one waits its turn")
    pictured("waiting", 1)
    pair.wait(w, lambda f: idle(f, 3) and any("waits its turn" in text for _, text in f["state"]["messages"]),
              "the waiting message was not taken", 90)
    pictured("taken", 1)

    w = j.restart()
    w.click("noah-home")
    pair.wait(w, lambda f: f["state"]["home"] and len(f["state"]["messages"]) >= 5, "the chat did not come back", 40)
    pictured("reopened", 1)
    w.resize("narrow")
    pair.shot(w, j.out, "user-bubble-narrow", settle=1)
    w.resize("wide")
