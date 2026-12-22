"""Chat files lane: a file delivered in a chat opens where it can be read, and the Artifacts
panel opens on the item clicked. Synthetic files only (`chat_files_fixture`).

Order of the chat's cards (MEDIA lines): notes.md, report_parser.py, chart.png, server.log
(large: loads for a moment), deleted-results.csv (missing), firmware.dat (binary),
release-bundle.zip (opens with its app), telemetry-dump.json (too large).
With PARITY_FILES_REMOTE=1 the client treats every file as living on the connected machine.
"""
import json
import os
import time
from pathlib import Path

from parity_driver import apply_rect, require

SESSION = "chat-files"
OTHER = "chat-files-other"
CARDS = ("notes.md", "report_parser.py", "chart.png", "server.log", "deleted-results.csv",
         "firmware.dat", "release-bundle.zip", "telemetry-dump.json")
MEDIA = ("media-fallback/", "media-image/", "media-loading/")
SIZES = {"files-small": [1024, 720], "files-large": [1600, 1160]}
OUT = [Path(".")]


def remote():
    return os.environ.get("PARITY_FILES_REMOTE") == "1"


def files(frame):
    return frame["state"]["files"]


def root():
    return Path(os.environ["HOME"]) / "chat-files"


def reads():
    log = root().parent / "chat-files-reads.jsonl"
    return [json.loads(line) for line in log.read_text().splitlines()] if log.is_file() else []


def rect(frame, name):
    return apply_rect(frame["anchors"][name])


def visible(frame, name):
    if name not in frame["anchors"] or "transcript-viewport" not in frame["anchors"]:
        return False
    left, top, right, bottom = rect(frame, name)
    vl, vt, vr, vb = rect(frame, "transcript-viewport")
    return top >= vt and bottom <= vb and left < vr and right > vl


def cards(frame):
    """The delivered files' anchors, top to bottom (they keep the reply's order)."""
    names = [n for n in frame["anchors"] if n.startswith(MEDIA)]
    return sorted(names, key=lambda n: rect(frame, n)[1])


def wheel(window, up, count=3):
    left, top, right, bottom = rect(window.read(), "transcript-viewport")
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(count):
        button = 4 if up else 5
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(.03)
    time.sleep(.2)


def card(window, index):
    """Scrolls the chat until card `index` is whole in view; its anchor."""
    for _ in range(40):
        frame = window.read()
        found = cards(frame)
        if len(found) == len(CARDS) and visible(frame, found[index]):
            return found[index]
        above = len(found) == len(CARDS) and rect(frame, found[index])[1] < rect(frame, "transcript-viewport")[1]
        wheel(window, up=above or len(found) < len(CARDS))
    frame = window.read()
    window.png(OUT[0] / "chat-files-card-not-in-view.png")
    print("cards", [(n, frame["anchors"][n]["rect"]) for n in cards(frame)],
          "viewport", frame["anchors"].get("transcript-viewport"), "session", frame["state"].get("session"))
    raise AssertionError(f"card {CARDS[index]} never came into view")


def opened(window, index, preview=None, error=None, reason=""):
    """Opens card `index`; the sidebar shows Artifacts with that very file selected.
    A plain click does it, except on a picture, whose click opens the viewer instead."""
    if preview == "image":
        menu(window, index)
        window.click("file-menu-preview")
    else:
        window.click(card(window, index))
    name = CARDS[index]

    def shown(f):
        state = files(f)
        if not (state["artifacts"] and (state["selected"] or "").endswith(name)):
            return False
        if error:
            return error in (state["previewError"] or "")
        return state["preview"] == preview and not state["previewLoading"]
    frame = window.wait(shown, reason or f"clicking {name} did not open it in the sidebar")
    state = files(frame)
    row = f"rightbar-item-{state['selectedIndex']}"
    require(state["selectedIndex"] is not None, f"{name} is not selected in the Artifacts list")

    def in_view(f):
        if row not in f["anchors"] or files(f)["revealPending"]:
            return False
        _, top, _, bottom = rect(f, row)
        _, panel_top, _, panel_bottom = rect(f, "rightbar-panel")
        return panel_top <= top and bottom <= panel_bottom
    try:
        return window.wait(in_view, f"{name}'s row is not scrolled into view")
    except Exception:
        frame = window.read()
        window.png(OUT[0] / "chat-files-row-not-in-view.png")
        print("row", frame["anchors"].get(row), "panel", frame["anchors"].get("rightbar-panel"), files(frame))
        raise


def shot(window, out, size, label):
    time.sleep(.3)
    window.png(out / f"chat-files-{label}-{size}.png")


def hover(window, anchor):
    left, top, right, bottom = rect(window.read(), anchor)
    window.ids.move_in_client(window.window, round(left + (right - left) * .4), round((top + bottom) / 2))
    time.sleep(.3)


def menu(window, index):
    window.right_click(card(window, index))
    return window.wait(lambda f: "file-menu" in f["anchors"] and (files(f)["menu"] or "").endswith(CARDS[index]),
                       "right click did not open the file menu")


def picture_pass(window, out, size):
    """A plain click on a picture opens it over the window and leaves the sidebar alone."""
    before = files(window.read())
    window.click(card(window, 2))
    frame = window.wait(lambda f: (f["state"].get("imageViewer") or {}).get("ready")
                        and f["state"]["imageViewer"]["name"] == CARDS[2],
                        "clicking the picture did not open it in the viewer")
    after = files(frame)
    require((after["artifacts"], after["selected"]) == (before["artifacts"], before["selected"]),
            "clicking the picture touched the sidebar")
    shot(window, out, size, "picture")
    window.ids.key("Escape")
    window.wait(lambda f: f["state"].get("imageViewer") is None, "Escape did not close the viewer")


def local_pass(window, out, size):
    picture_pass(window, out, size)
    frame = opened(window, 0, preview="markdown")
    require("rightbar-markdown" in frame["anchors"], "Markdown is not rendered")
    shot(window, out, size, "markdown")
    opened(window, 1, preview="python")
    shot(window, out, size, "code")
    opened(window, 2, preview="image")
    shot(window, out, size, "image")
    window.click(card(window, 3))
    window.wait(lambda f: files(f)["previewLoading"] and (files(f)["selected"] or "").endswith("server.log"),
                "the large file shows no loading state")
    shot(window, out, size, "loading")
    window.wait(lambda f: files(f)["preview"] == "text" and not files(f)["previewLoading"], "large file never showed")
    shot(window, out, size, "large")
    opened(window, 4, error="no longer there")
    shot(window, out, size, "missing")
    opened(window, 5, error="isn't text")
    shot(window, out, size, "binary")
    opened(window, 7, error="too large")
    shot(window, out, size, "too-large")
    # A kind the sidebar cannot show opens with its app, at once.
    before = files(window.read())["selected"]
    window.click(card(window, 6))
    frame = window.wait(lambda f: (files(f)["opened"] or [""])[0].endswith("release-bundle.zip"),
                        "the archive did not open with its app")
    require(files(frame)["selected"] == before, "opening with the app changed the sidebar")


def actions_pass(window, out, size):
    anchor = card(window, 0)
    hover(window, anchor)
    window.wait(lambda f: any(n.startswith("media-more/") for n in f["anchors"]), "hover actions did not appear")
    shot(window, out, size, "hover")
    menu(window, 0)
    shot(window, out, size, "menu")
    labels = [n for n in window.read()["anchors"] if n.startswith("file-menu-")]
    expected = {"file-menu-preview", "file-menu-open", "file-menu-save", "file-menu-copy"}
    if not remote():
        expected.add("file-menu-reveal")
    require(set(labels) == expected, f"file menu offers {labels}")
    window.click("file-menu-copy")
    window.wait(lambda f: files(f)["menu"] is None and files(f)["notice"] and files(f)["notice"][0] == "Path copied",
                "Copy path gave no confirmation")
    menu(window, 0)
    window.click("file-menu-save")
    saved = Path(os.environ["HOME"]) / "saved" / "notes.md"
    window.wait(lambda f: saved.is_file() and (files(f)["notice"] or [""])[0].startswith("Saved"),
                "Save as… did not save the file")
    require(saved.read_bytes() == (root() / "notes.md").read_bytes(), "the saved copy differs")
    shot(window, out, size, "saved")
    if not remote():
        menu(window, 0)
        window.click("file-menu-reveal")
        window.wait(lambda f: files(f)["opened"] == [str(root() / "notes.md"), True], "Show in folder did nothing")


def adversarial_pass(window, out, size):
    # Double click: the file is read once.
    opened(window, 1, preview="python")
    count = len(reads())
    window.click(card(window, 1))
    window.click(card(window, 1))
    time.sleep(.6)
    require(len(reads()) == count, "a second click on the open file read it again")
    # A click while another preview loads: the last click wins, the slow reply is dropped.
    window.click(card(window, 3))
    window.wait(lambda f: files(f)["previewLoading"], "the large file did not start loading")
    opened(window, 0, preview="markdown", reason="a click during a load did not win")
    time.sleep(1.5)
    state = files(window.read())
    require(state["selected"].endswith("notes.md") and state["preview"] == "markdown",
            "the slow reply replaced the file clicked after it")
    # The sidebar already on another tab: a click brings Artifacts back with the file selected.
    window.click("rightbar-changes")
    window.wait(lambda f: not files(f)["artifacts"], "Changes tab did not open")
    opened(window, 2, preview="image", reason="a click from the Changes tab did not open Artifacts on the file")
    # The closed sidebar opens on the file.
    window.click("rightbar-close")
    window.wait(lambda f: not files(f)["artifacts"], "the sidebar did not close")
    opened(window, 0, preview="markdown", reason="a closed sidebar did not open on the file")
    # A path with spaces and ünïcode, linked in the reply's prose.
    def plan(f):
        return next((n for n, a in f["anchors"].items()
                     if (a.get("text") or {}).get("value", "").startswith("The plan is in")), None)
    for _ in range(40):
        if visible(window.read(), plan(window.read()) or ""):
            break
        wheel(window, up=False)
    link = plan(window.read())
    require(link and visible(window.read(), link), "the linked plan is not painted")
    text = window.read()["anchors"][link]["text"]
    # One short line: its painted width, and characters about evenly wide along it.
    left, top, right, bottom = [v / 64 for v in text["lineRects"][0]]
    at = text["value"].index("Q4 plan") + 3
    window.ids.move_in_client(window.window, round(left + (right - left) * at / len(text["value"])),
                              round((top + bottom) / 2))
    window.ids.button(True)
    window.ids.button(False)
    window.wait(lambda f: (files(f)["selected"] or "").endswith("ünïcode notes.md") and files(f)["preview"] == "markdown",
                "the unicode path did not open")
    # The code block's own button selects that snippet.
    for _ in range(40):
        code = next((n for n in window.read()["anchors"] if n.startswith("code-artifacts/")), "")
        if visible(window.read(), code):
            break
        wheel(window, up=False)
    window.click(code)
    window.wait(lambda f: (files(f)["selected"] or "").startswith("code:") and files(f)["preview"] == "python",
                "the code block's button did not select its snippet")
    # Another chat opens beside this one, with its own (empty) panel; closed again, a click
    # opens this chat's file.
    window.click(f"stored:{OTHER}")
    window.wait(lambda f: f["state"].get("session") == OTHER and files(f)["selected"] is None,
                "another chat's panel kept this chat's selection")
    window.ids.key("w", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["tabs"] == 1 and f["state"].get("session") == SESSION,
                "the second chat did not close")
    opened(window, 1, preview="python", reason="a file did not open after another chat was open")


def remote_pass(window, out, size):
    """Every file lives on the connected machine: opening and saving go through the gateway."""
    opened(window, 0, preview="markdown")
    count = len(reads())
    menu(window, 0)
    window.click("file-menu-open")
    frame = window.wait(lambda f: files(f)["opened"] and files(f)["opened"][0].endswith("notes.md"),
                        "Open with default app did not fetch the file")
    copy = Path(files(frame)["opened"][0])
    original = (root() / "notes.md").read_bytes()
    got = copy.read_bytes() if copy.is_file() else None
    require(copy != root() / "notes.md" and got == original,
            f"the opened copy is not the gateway's file: {copy} {len(got or b'')} vs {len(original)} bytes")
    fetched = reads()[count:]
    require([r["route"] for r in fetched] == ["/api/fs/read-data-url"] and fetched[0]["session_id"] == SESSION,
            f"the file did not come through the gateway route: {fetched}")
    menu(window, 4)
    window.click("file-menu-open")
    window.wait(lambda f: "no longer there" in ((files(f)["notice"] or [""])[0]),
                "a missing remote file gave no clear sentence")
    shot(window, out, size, "remote-missing")


def themes_pass(window, out, size):
    """Light, and glass over a transparent window: the card, its menu and the preview stay legible."""
    from shell_acceptance import rightbar_theme, set_appearance
    for label, apply in (("light", lambda: set_appearance(window, "Light", False)),
                         ("glass", lambda: rightbar_theme(window, out, True))):
        apply()
        window.click(f"stored:{SESSION}")
        window.wait(lambda f: f["state"].get("session") == SESSION and len(cards(f)) == len(CARDS),
                    "the files chat did not paint its cards")
        opened(window, 0, preview="markdown")
        hover(window, card(window, 0))
        shot(window, out, size, f"{label}-markdown")
        menu(window, 1)
        shot(window, out, size, f"{label}-menu")
        opened(window, 4, error="no longer there")
        shot(window, out, size, f"{label}-missing")
    set_appearance(window)


def journey(window, out, log):
    from shell_acceptance import set_appearance
    OUT[0] = out
    set_appearance(window)
    for size, viewport in SIZES.items():
        window.runner.contract["viewports"][size] = viewport
        window.resize(size)
        window.click(f"stored:{SESSION}")
        window.wait(lambda f: f["state"].get("session") == SESSION and len(cards(f)) == len(CARDS),
                    "the files chat did not paint its cards")
        shot(window, out, size, "chat")
        if remote():
            remote_pass(window, out, size)
            actions_pass(window, out, size)
            continue
        local_pass(window, out, size)
        actions_pass(window, out, size)
        adversarial_pass(window, out, size)
    if not remote():
        themes_pass(window, out, "files-large")
    print(f"chat files: {'remote' if remote() else 'local'} journey passed")
