"""The real-pair journey's GenUI board step: boards through stalled, refused and dropped reads."""

import json
import time


def stalled_boards(j, check, pair):
    wait, send, shot, new_chat = pair.wait, pair.send, pair.shot, pair.new_chat
    w, b = j.window, j.backend
    b.stop()
    config = b.config()
    assert "\nplugins:" not in config, "the home already selects plugins"
    (b.home / "config.yaml").write_text(config + "\nplugins:\n  enabled: [hermes-genui]\n", encoding="utf-8")
    b.set_control("genui.json", True)
    b.start()
    wait(w, lambda f: f["state"]["boot"] == "ready" and "hermes-genui" in f["state"]["nativeInventory"]["enabled"],
         "GenUI did not load", 90)
    folder = b.home / "plugin-data" / "hermes-genui" / "blocks"
    folder.mkdir(parents=True, exist_ok=True)

    def write(address, words):
        (folder / f"{address}.json").write_text(json.dumps([{"type": "text", "text": words}]), encoding="utf-8")

    def drawn(frame, address):
        return next(([n["text"] for n in v["nodes"] if n["text"]] for v in frame["state"]["nativePlugins"]
                     if v["resource"] == address), None)

    def watch(address, seconds):
        """Every distinct picture of the board, with when it appeared."""
        seen, began = [], time.monotonic()
        while time.monotonic() - began < seconds:
            now = drawn(w.read(), address)
            if not seen or seen[-1][1] != now:
                seen.append((round(time.monotonic() - began, 1), now))
            time.sleep(0.1)
        return seen

    def reads(address, since):
        return [round(r["at"] - since, 1) for r in b.calls("board-reads.jsonl")
                if r["path"].endswith(address) and r["at"] >= since]

    def ask(address):
        b.set_control("model.json", {"reply": f'Here.\n\n::blocks{{id="{address}"}}'})
        send(w, f"show board {address}")

    new_chat(w)
    write("aaaa0001", "First words")
    ask("aaaa0001")
    wait(w, lambda f: "First words" in (drawn(f, "aaaa0001") or []), "the board did not load")
    time.sleep(2)

    since = time.time()
    b.set_control("boards.json", "stall")
    seen = watch("aaaa0001", 45)
    print(f"STEP stalled reads: sent {reads('aaaa0001', since)}, drawn {seen}", flush=True)
    check("stalled past the timeout: the loaded board never changed", len(seen) == 1, seen)
    shot(w, j.out, "boards-stalled")

    since = time.time()
    b.set_control("boards.json", "refuse")
    seen = watch("aaaa0001", 60)
    sent = reads("aaaa0001", since)
    print(f"STEP refused reads: sent {sent}, drawn {seen}", flush=True)
    check("failing reads: the loaded board never changed", len(seen) == 1, seen)
    check("failing reads: checks back off", 1 <= len(sent) <= 4, sent)

    ask("aaaa0002")
    wait(w, lambda f: any("Could not load" in t for t in drawn(f, "aaaa0002") or []) or
         drawn(f, "aaaa0002") and "Loading…" not in drawn(f, "aaaa0002"), "the first load did not fail")
    seen = watch("aaaa0002", 25)
    print(f"STEP failed first load: drawn {seen}", flush=True)
    check("a failed first load: one steady error with Retry", len(seen) == 1 and "Retry loading" in seen[0][1], seen)
    shot(w, j.out, "boards-first-load")

    write("aaaa0001", "Newer words")
    write("aaaa0002", "Late words")
    b.set_control("boards.json", None)
    w.click(next(name for name in w.read()["anchors"] if "retry-plugin" in name))
    wait(w, lambda f: "Late words" in (drawn(f, "aaaa0002") or []), "Retry did not load the board", 5)
    check("Retry loads the board", True)
    wait(w, lambda f: "Newer words" in (drawn(f, "aaaa0001") or []), "the board did not recover by itself", 65)
    check("the loaded board catches up without a Retry", True)

    b.kill()
    seen = watch("aaaa0001", 12)
    b.start()
    seen += watch("aaaa0001", 20)
    print(f"STEP gateway killed: drawn {seen}", flush=True)
    check("gateway killed and back: the board stays", all("Newer words" in (s or []) for _, s in seen), seen)
    shot(w, j.out, "boards-recovered")
