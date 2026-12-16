"""PARITY_GENUI_ROUNDS_ONLY=1: two replies naming one live board, then a fresh round on its own board.

Synthetic fixture only (`genui_rounds_fixture.py`). Reply one draws board 3830a5e7 v1. Reply two
updates that board in place and pastes the same tag while still streaming: the shared view must
reload at once (a `/state` read, which only a load makes, never the timed poll), the streaming
reply mounts the board rather than its raw tag, and both replies show v2. A third reply draws a different round on a new address: the earlier board keeps v2.
"""
import json
import time

from genui_rounds_fixture import ROUNDS_FIRST, ROUNDS_FRESH, ROUNDS
from parity_driver import require


def journey(window, out, log):
    stage = log.with_name("genui-rounds-stage")
    reads = log.with_name("genui-rounds-reads.json")
    stage.unlink(missing_ok=True)
    reads.unlink(missing_ok=True)

    def view(frame, address):
        for row in frame["state"].get("nativePlugins") or []:
            if row["plugin"] == "hermes-genui" and row["resource"] == address and not row["loading"]:
                return " ".join(n["text"] or "" for n in row["nodes"])
        return None

    def shows(frame, address, names):
        text = view(frame, address)
        return text is not None and all(n in text for n in names)

    def shot(name):
        window.ids.move(0, 0)
        time.sleep(0.2)
        window.png(out / name)

    def send(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")

    send("fixture rounds first")
    window.wait(lambda f: shows(f, ROUNDS_FIRST, ROUNDS["v1"]) and not f["state"]["running"],
                "the first round did not draw")
    shot("genui-rounds-first.png")

    loaded = len([r for r in json.loads(reads.read_text()) if r["path"].endswith("/state")])
    sent = time.time()
    send("fixture rounds update")
    # Still streaming, and well inside the 5 s poll interval: only a reload can show v2 this soon.
    frame = window.wait(lambda f: f["state"]["running"] and shows(f, ROUNDS_FIRST, ROUNDS["v2"]),
                        "the reply pasting the updated board still shows the old round while streaming")
    # The streaming reply itself mounts the board (not its raw tag) before it settles.
    frame = window.wait(lambda f: f["state"]["running"] and "stream-plugin-block" in f["anchors"],
                        "the streaming reply showed its pasted tag as text instead of the board")
    require(time.time() - sent < 4, f"v2 took {time.time() - sent:.1f}s: that is the timed poll, not a reload")
    after = [r for r in json.loads(reads.read_text()) if r["path"].endswith("/state")]
    require(len(after) > loaded and after[-1]["at"] >= sent,
            f"v2 arrived without the pasted tag reloading the board: {after}")
    require(not any(n in view(frame, ROUNDS_FIRST) for n in ROUNDS["v1"][:1]), "the shared board still shows v1 text")
    shot("genui-rounds-update-streaming.png")

    stage.write_text("release")
    window.wait(lambda f: not f["state"]["running"] and shows(f, ROUNDS_FIRST, ROUNDS["v2"]),
                "the settled update reply lost the new round")
    shot("genui-rounds-update-settled.png")

    send("fixture rounds fresh")
    frame = window.wait(lambda f: not f["state"]["running"] and shows(f, ROUNDS_FRESH, ROUNDS["fresh"]),
                        "the fresh round did not draw on its own board")
    require(shows(frame, ROUNDS_FIRST, ROUNDS["v2"]), "a fresh round disturbed the earlier board")
    shot("genui-rounds-fresh.png")
