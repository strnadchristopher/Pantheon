"""Real desktop inputs and remote Active/latest pushes on an otherwise idle socket."""
import json
import time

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
    window.ids.key("k", "Control_L")
    window.state(overlay="palette")
    window.click("paletteInput")
    window.ids.type_ascii(sid.rsplit("-", 1)[-1])
    def preview_in_view(frame):
        anchors = frame["anchors"]
        preview = anchors.get(f"goto-line:{sid}")
        if preview is None:
            return False
        _, top, _, bottom = apply_rect(preview)
        _, palette_top, _, palette_bottom = apply_rect(anchors["palette"])
        return palette_top <= top < bottom <= palette_bottom
    window.wait(preview_in_view, "Go To did not paint the chat preview in the palette")
    time.sleep(0.25)
    window.png(out / "goto-preview.png")
    window.ids.key("Escape")
    window.ready()
    window.click("sidebar-search")
    window.ids.type_ascii(sid.rsplit("-", 1)[-1])
    window.wait(lambda f: "group-Results" in f["anchors"] and f"row-line:{sid}" in f["anchors"],
                "Search did not paint the chat preview")
    time.sleep(0.25)
    window.png(out / "search-preview.png")
    window.ids.key("Escape")

    send_marker(log, "active-remote-close", sid)
    window.wait(lambda f: sid not in active(f)["group"], "closing on another client left the chat Active")
    window.png(out / "active-remote-close.png")
    send_marker(log, "active-remote-open", sid)
    window.wait(lambda f: sid in active(f)["group"], "opening on another client did not make the chat Active")

    window.click(row)
    window.wait(lambda f: f["state"]["session"] == sid, "the Active row did not open its chat")

    # Work the gateway archived leaves Active, but the person may be reading it: the tile stays.
    send_marker(log, "active-archived", sid)
    window.wait(lambda f: sid not in active(f)["group"], "an archived chat stayed Active")
    time.sleep(3.5)
    require(window.state()["state"]["session"] == sid, "archiving a chat closed the tile someone was reading")
    send_marker(log, "active-remote-open", sid)
    window.wait(lambda f: sid in active(f)["group"], "the chat did not return to Active")

    # Closed on another client while it is open here: its tile closes too.
    send_marker(log, "active-remote-close", sid)
    window.wait(lambda f: sid not in active(f)["group"] and f["state"]["session"] != sid,
                "closing on another client left the chat's tile open")
    window.png(out / "active-remote-close-tile.png")
    send_marker(log, "active-remote-open", sid)
    window.wait(lambda f: sid in active(f)["group"], "the closed chat did not return to Active")
    window.click(row)
    window.wait(lambda f: f["state"]["session"] == sid, "a chat closed elsewhere did not open again")
    time.sleep(3.5)
    require(window.state()["state"]["session"] == sid, "a chat opened again was closed by its earlier close")
    window.ids.key("w", "Control_L")
    window.wait(lambda f: sid not in active(f)["group"], "closing the desktop tile left the chat Active")
    print("Shared Active and stable live previews passed", flush=True)
