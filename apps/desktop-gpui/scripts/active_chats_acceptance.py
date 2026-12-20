"""Real desktop inputs and remote Active/latest pushes on an otherwise idle socket."""
import json

from parity_driver import apply_rect, require


def active(frame):
    return frame["state"]["activeChats"]


def send_marker(log, filename, contents):
    path = log.with_name(filename)
    pending = path.with_suffix(".pending")
    pending.write_text(contents, encoding="utf-8")
    pending.replace(path)


def journey(window, out, log):
    frame = window.wait(lambda f: active(f)["shared"] and len(active(f)["group"]) == 2,
                        "the initial gateway Active list was not installed")
    first, second = active(frame)["group"]
    sid = next(sid for sid in (first, second) if f"row-line:{sid}" in frame["anchors"])
    row = f"stored:{sid}"
    before = apply_rect(frame["anchors"][row])
    send_marker(log, "latest-push.json", json.dumps({
        "session_id": sid, "latest": "Checking the cache and running the workspace test suite",
    }))
    frame = window.wait(lambda f: active(f)["lines"].get(sid, "").startswith("Checking the cache"),
                        "a session.latest push did not update the row")
    require(apply_rect(frame["anchors"][row]) == before, "the row moved when its preview changed")
    window.png(out / "active-preview.png")

    send_marker(log, "active-remote-close", sid)
    window.wait(lambda f: sid not in active(f)["group"], "closing on another client left the chat Active")
    window.png(out / "active-remote-close.png")
    send_marker(log, "active-remote-open", sid)
    window.wait(lambda f: sid in active(f)["group"], "opening on another client did not make the chat Active")

    window.click(row)
    window.wait(lambda f: f["state"]["session"] == sid, "the Active row did not open its chat")
    window.ids.key("w", "Control_L")
    window.wait(lambda f: sid not in active(f)["group"], "closing the desktop tile left the chat Active")
    print("Shared Active and stable live previews passed", flush=True)
