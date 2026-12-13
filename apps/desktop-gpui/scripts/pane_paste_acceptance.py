"""XTest journey: three side-by-side chats, a quoted reply above GenUI boards, and
image paste previews in the draft. Synthetic fixture data and a private clipboard only."""
import json
import struct
import subprocess
import sys
import time
import zlib

from fixture import PANE_BOARDS, PANE_FLOW, PANE_LEFT, PANE_MIDDLE, PANE_QUOTE, PANE_RIGHT, PANE_TAIL
from parity_driver import apply_rect, require
from transcript_acceptance import wheel

# The pasted picture: four flat quadrants, so the thumbnail's pixels can be read back.
QUADRANTS = ((220, 40, 40), (40, 180, 60), (40, 70, 220), (235, 200, 30))
PNG_SIZE = (160, 120)


def shot(window, out, name):
    path = out / f"pane-paste-{name}.png"
    frame = window.read()
    window.png(path)
    path.with_suffix(".json").write_text(json.dumps(frame, indent=2), encoding="utf-8")
    return path, frame


def rect(frame, name):
    return apply_rect(frame["anchors"][name])


def by_text(frame, value):
    return next((name for name, anchor in frame["anchors"].items()
                 if name.startswith("transcript-text/") and (anchor.get("text") or {}).get("value") == value), None)


def lines(frame, name):
    return [[v / 64 for v in line] for line in frame["anchors"][name]["text"]["lineRects"]]


def tiles(frame):
    return sorted((rect(frame, name) for name in frame["anchors"]
                   if name.startswith("tile") and name[4:].isdigit()), key=lambda box: box[0])


def inside(inner, outer, slack=1.0):
    return (outer[0] - slack <= inner[0] and inner[2] <= outer[2] + slack
            and outer[1] - slack <= inner[1] and inner[3] <= outer[3] + slack)


def contained_text(frame, name, what):
    """Every shaped line paints inside the box layout gave the text."""
    box = rect(frame, name)
    shaped = lines(frame, name)
    require(shaped, f"{what}: no shaped lines")
    for line in shaped:
        require(inside(line, box), f"{what}: line {line} paints outside its box {box}")
    text = frame["anchors"][name]["text"]["value"]
    # One glyph per line is the reported failure; real wrapping keeps whole words.
    require(len(shaped) <= max(1, len(text) // 6),
            f"{what}: {len(shaped)} lines for {len(text)} characters (glyph-per-line wrap)")
    return box


def open_chat(window, session):
    window.click("stored:" + session, from_edge=(18, 18))
    return window.state(session=session, refreshing=False)


def boards_loaded(frame):
    views = {v["resource"]: v for v in frame["state"]["nativePlugins"]
             if v["plugin"] == "hermes-genui" and v["session"] == PANE_MIDDLE}
    return all(board in views and not views[board]["loading"] and not views[board]["error"]
               for board in PANE_BOARDS)


def show_quote(window):
    """Scroll the middle transcript until the quote and the first flow node both paint."""
    frame = window.wait(lambda f: f["state"]["session"] == PANE_MIDDLE and boards_loaded(f),
                        "the middle chat's GenUI boards did not load")
    left, top, right, bottom = rect(frame, "transcript-viewport")
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(60):
        frame = window.read()
        quote, node = by_text(frame, PANE_QUOTE), "plugin-node/1/0" if "plugin-node/1/0" in frame["anchors"] else None
        if quote and node and rect(frame, quote)[1] >= top and rect(frame, node)[3] <= bottom:
            break
        # The list starts at the tail; earlier content is revealed by wheeling up.
        later = quote and (not node or rect(frame, node)[3] > bottom) and rect(frame, quote)[1] >= top
        wheel(window, 1, up=not later)
        time.sleep(.05)
    else:
        raise RuntimeError("the quote and the first flow node never shared the viewport")
    time.sleep(.3)
    return window.wait(lambda f: by_text(f, PANE_QUOTE) and "plugin-node/1/0" in f["anchors"],
                       "the quote or flow text left the viewport")


def check_boards(frame, label):
    pane = tiles(frame)[1]
    quote = by_text(frame, PANE_QUOTE)
    require(quote, f"{label}: the blockquote did not paint")
    quote_box = contained_text(frame, quote, f"{label} quote")
    require(pane[0] <= quote_box[0] and quote_box[2] <= pane[2], f"{label}: quote leaves its pane")
    flow = []
    for index, text in enumerate(PANE_FLOW):
        node = f"plugin-node/1/{index}"
        require(node in frame["anchors"], f"{label}: flow node {text!r} did not paint")
        box = rect(frame, node)
        require(inside(box, rect(frame, "plugin-node/1/nodes")),
                f"{label}: {text!r} escapes the flow: {box}")
        require(box[3] - box[1] < 240, f"{label}: glyph-per-line wrap in {text!r}: {box}")
        require(rect(frame, node)[2] - rect(frame, node)[0] >= 96,
                f"{label}: flow node {text!r} was squeezed to {rect(frame, node)}")
        require(pane[0] <= box[0] and box[2] <= pane[2], f"{label}: flow node {text!r} leaves its pane")
        flow.append(rect(frame, node))
    for a, b in zip(flow, flow[1:]):
        require(a[2] <= b[0] + 1 or a[3] <= b[1] + 1, f"{label}: flow nodes overlap: {a} {b}")
    require(quote_box[3] <= min(box[1] for box in flow), f"{label}: the quote overlaps the board")
    flow_bottom = max(box[3] for box in flow)
    choices = rect(frame, "plugin-node/2/choices")
    for i in range(2):
        control = rect(frame, f"plugin-control/2/{i}")
        require(inside(control, choices) and control[2] - control[0] >= 96,
                f"{label}: squeezed step {i}: {control} in {choices}")
    require(flow_bottom <= choices[1] and choices[3] <= rect(frame, "plugin-node/2/detail")[1],
            f"{label}: steps overlap the flow or detail")
    # The second board (and the prose after it) must start below everything the first painted.
    require(rect(frame, "plugin-node/3/items")[1] >= flow_bottom, f"{label}: flow overlaps checks")
    tail = by_text(frame, PANE_TAIL)
    if tail:
        require(rect(frame, tail)[1] >= flow_bottom, f"{label}: flow overlaps prose")
    return flow_bottom


def png(path):
    width, height = PNG_SIZE
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            rows.extend(QUADRANTS[(y >= height // 2) * 2 + (x >= width // 2)])

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b""))


def clipboard_png():
    """X11 CLIPBOARD owner on the private display offering one image/png."""
    from Xlib import X, display, protocol
    value = sys.stdin.buffer.read()
    connection = display.Display()
    owner = connection.screen().root.create_window(0, 0, 1, 1, 0, X.CopyFromParent)
    selection = connection.intern_atom("CLIPBOARD")
    targets = connection.intern_atom("TARGETS")
    image = connection.intern_atom("image/png")
    owner.set_selection_owner(selection, X.CurrentTime)
    connection.sync()
    print("ready", flush=True)
    while True:
        event = connection.next_event()
        if event.type != X.SelectionRequest:
            continue
        prop = event.property or event.target
        if event.target == targets:
            event.requestor.change_property(prop, connection.intern_atom("ATOM"), 32, [targets, image])
        elif event.target == image:
            event.requestor.change_property(prop, image, 8, value)
        else:
            prop = X.NONE
        event.requestor.send_event(protocol.event.SelectionNotify(
            time=event.time, requestor=event.requestor, selection=event.selection,
            target=event.target, property=prop))
        connection.flush()


def thumbnails(frame, key):
    return {name: rect(frame, name) for name in frame["anchors"]
            if name.startswith(f"composer-thumbnail/{key}-")}


def pixel(path, x, y):
    return tuple(subprocess.check_output(
        ["magick", str(path), "-crop", f"1x1+{round(x)}+{round(y)}", "+repage", "-depth", "8", "RGB:-"],
        timeout=10))


def check_picture(path, box):
    """The thumbnail shows the pasted picture (cover crop), not a placeholder."""
    left, top, right, bottom = box
    w, h = right - left, bottom - top
    # Avoid the remove control in the top-right corner.
    red = pixel(path, left + w * .25, top + h * .25)
    blue = pixel(path, left + w * .25, top + h * .75)
    yellow = pixel(path, left + w * .75, top + h * .75)
    require(len(red) == len(blue) == len(yellow) == 3, "could not sample the thumbnail")
    require(red[0] > red[1] + 80 and red[0] > red[2] + 80, f"thumbnail top-left is not the red quadrant: {red}")
    require(blue[2] > blue[0] + 80 and blue[2] > blue[1] + 60, f"thumbnail bottom-left is not blue: {blue}")
    require(yellow[0] > yellow[2] + 80 and yellow[1] > yellow[2] + 80, f"thumbnail bottom-right is not yellow: {yellow}")


def attachments(frame):
    return frame["state"]["composerAttachments"]


def paste_journey(window, out, log, middle):
    private = window.observe.parent
    picture = private / "pasted.png"
    png(picture)
    calls_file = log.with_name("composer-calls.jsonl")

    def calls():
        return [json.loads(line) for line in calls_file.read_text().splitlines()] if calls_file.exists() else []

    before = len(calls())
    owner = subprocess.Popen([sys.executable, "-B", __file__, "--clipboard-png"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    assert owner.stdin is not None and owner.stdout is not None
    owner.stdin.write(picture.read_bytes())
    owner.stdin.close()
    try:
        require(owner.stdout.readline() == b"ready\n", "fixture clipboard did not become ready")
        window.click("draft")
        window.state(session=PANE_MIDDLE, draftFocused=True)
        window.ids.type_ascii("Review the pasted image")
        window.state(draft="Review the pasted image")
        window.ids.key("v", "Control_L")
        frame = window.wait(lambda f: len(attachments(f)) == 1 and attachments(f)[0]["thumbnail"]
                            and len(thumbnails(f, attachments(f)[0]["tile"])) == 1,
                            "the pasted image did not paint a thumbnail in the draft")
        key = attachments(frame)[0]["tile"]
        time.sleep(.4)
        path, frame = shot(window, out, "thumbnail")
        (first, box), = thumbnails(frame, key).items()
        require(inside(box, middle) and inside(box, rect(frame, "composer")),
                f"thumbnail {box} is not in the middle composer {rect(frame, 'composer')}")
        require(box[2] - box[0] >= 48 and box[3] - box[1] >= 48, f"thumbnail is too small to recognise: {box}")
        check_picture(path, box)
        remove = "composer-attachment-remove/" + first.removeprefix("composer-thumbnail/")
        require(remove in frame["anchors"] and inside(rect(frame, remove), box),
                "the remove control is not on its thumbnail")
        r = rect(frame, remove)
        require(r[2] - r[0] >= 20 and r[3] - r[1] >= 20, f"remove target is smaller than 20px: {r}")

        window.click("draft")
        window.ids.key("v", "Control_L")
        frame = window.wait(lambda f: len(thumbnails(f, key)) == 2, "a second paste did not add a thumbnail")
    finally:
        owner.terminate()
        owner.wait(timeout=3)

    # A non-image file keeps the existing named chip.
    (private / "notes.txt").write_text("Synthetic pane notes")
    (private / "composer-files.json").write_text(json.dumps([str(private / "notes.txt")]))
    window.click("composer-attach")
    # Attaching a file uploads every queued attachment; let them settle before removing one.
    frame = window.wait(lambda f: len(attachments(f)) == 3 and all(a["ready"] for a in attachments(f)),
                        "the non-image attachment did not join and stage with the draft")
    require(not attachments(frame)[2]["thumbnail"] and len(thumbnails(frame, key)) == 2,
            "a non-image file painted as a thumbnail")
    require(f"composer-attachment-{attachments(frame)[2]['id']}" in frame["anchors"], "file chip missing")
    shot(window, out, "mixed")

    # Draft isolation: the neighbour pane's draft has no attachments.
    window.ids.key("Right", "Control_L", "Alt_L")
    frame = window.state(session=PANE_RIGHT)
    require(attachments(frame) == [], f"the right pane's draft inherited attachments: {attachments(frame)}")
    right = tiles(frame)[2]
    require(all(not inside(box, right) for box in thumbnails(frame, key).values())
            and all(inside(box, tiles(frame)[1]) for box in thumbnails(frame, key).values()),
            "thumbnails painted outside the pasted pane")
    require(not any(name.startswith("composer-thumbnail/") and not name.startswith(f"composer-thumbnail/{key}-")
                    for name in frame["anchors"]), "another pane painted a thumbnail")
    shot(window, out, "isolated")
    window.ids.key("Left", "Control_L", "Alt_L")
    frame = window.state(session=PANE_MIDDLE)
    require(len(attachments(frame)) == 3, "the middle draft lost attachments after switching panes")

    # Remove the first image with its own control.
    window.click(remove)
    frame = window.wait(lambda f: len(attachments(f)) == 2 and first not in f["anchors"]
                        and len(thumbnails(f, key)) == 1, "the remove control did not drop its image")
    shot(window, out, "removed")

    window.click("draft")
    window.state(draft="Review the pasted image")
    window.ids.key("Return")
    frame = window.wait(lambda f: not f["state"]["running"] and f["state"]["draft"] == ""
                        and attachments(f) == [] and not thumbnails(f, key),
                        "Send did not take the image and file with the prompt")
    sent = [c for c in calls()[before:] if c.get("session_id") == PANE_MIDDLE]
    uploads = sum(c["method"] == "image.attach_bytes" for c in sent)
    # Attaching the file stages queued images early; a removed staged image is detached.
    require(uploads in (1, 2) and sum(c["method"] == "image.detach" for c in sent) == uploads - 1,
            f"image uploads and detaches do not match one kept image: {sent}")
    require(sum(c["method"] == "file.attach" for c in sent) == 1, f"expected one file upload: {sent}")
    require(any(c["method"] == "prompt.submit" and c["attachments"] == 1 for c in sent),
            f"the prompt was not submitted with exactly the kept image: {sent}")
    shot(window, out, "sent")


def journey(window, out, log):
    from shell_acceptance import set_appearance

    window.runner.contract["viewports"]["pane-paste"] = [1600, 1200]
    window.resize("pane-paste")
    set_appearance(window)
    blank = next(name for name in window.read()["anchors"] if name.startswith("tile-close-"))
    open_chat(window, PANE_LEFT)
    window.click(blank)
    window.state(session=PANE_LEFT, tabs=1)
    window.click("layout-columns")
    window.state(layout="columns")
    open_chat(window, PANE_MIDDLE)
    open_chat(window, PANE_RIGHT)
    frame = window.wait(lambda f: f["state"]["tabs"] == 3 and len(tiles(f)) == 3, "three panes did not paint")
    window.ids.key("Left", "Control_L", "Alt_L")
    window.state(session=PANE_MIDDLE)

    # Narrowest: three panes beside the sidebar.
    frame = show_quote(window)
    shot(window, out, "boards-narrow")
    check_boards(frame, "with sidebar")
    window.click("draft")
    window.ids.key("d", "Control_L")
    window.wait(lambda f: "show-sidebar" in f["anchors"], "sidebar did not hide")
    frame = show_quote(window)
    check_boards(frame, "without sidebar")
    shot(window, out, "boards")

    paste_journey(window, out, log, tiles(window.read())[1])
    print("Pane paste acceptance passed at 1600x1200", flush=True)


if __name__ == "__main__" and sys.argv[1:] == ["--clipboard-png"]:
    clipboard_png()