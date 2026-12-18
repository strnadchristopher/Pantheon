#!/usr/bin/env python3
"""Drive the observed GPUI fixture with XTest and capture its client or compositor output."""
import argparse
import ctypes as c
import ctypes.util
from http.server import BaseHTTPRequestHandler, HTTPServer
import itertools
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
from threading import Thread
import time

sys = os.sys
sys.dont_write_bytecode = True
from frame_capture import CaptureError, screenshot

DRAFT_SCENES = ("draft-focused", "draft-blurred", "draft-refocused")
PLUGIN_SCENES=("plugin-block","plugin-page","plugin-workspace")
# Probe anchors of the retired usage-stats card, details dialog and tray row.
USAGE_OFFER_ANCHORS = frozenset(("usage-offer", "usage-details", "usage-share", "usage-decline",
                                 "usage-later", "usage-review"))



def at_rest(frame):
    """Panes, the right sidebar and the plugin dock have stopped sliding, so a painted rect is where a
    click lands. Builds without workspace motion report no "motion" field and are always settled."""
    return not any(frame.get("state", {}).get("motion", {}).values())


class Unavailable(RuntimeError):
    pass


def require(condition, message):
    if not condition:
        raise Unavailable(message)
    return True


def eventually(read, accept, reason, seconds=12):
    end = time.monotonic() + seconds
    last = None
    while time.monotonic() < end:
        last = read()
        if last is not None and accept(last):
            return last
        time.sleep(0.05)
    raise Unavailable(reason)


def command(*argv):
    return subprocess.check_output(argv, stderr=subprocess.DEVNULL, text=True, timeout=5)


def x11_library(name):
    library = ctypes.util.find_library(name)
    if not library:
        raise Unavailable(f"missing X11 library {name}")
    return c.CDLL(library)


class ClientMessageData(c.Union):
    _fields_ = [("longs", c.c_long * 5)]


class ClientMessage(c.Structure):
    _fields_ = [("type", c.c_int), ("serial", c.c_ulong), ("send_event", c.c_int),
                ("display", c.c_void_p), ("window", c.c_ulong), ("message_type", c.c_ulong),
                ("format", c.c_int), ("data", ClientMessageData)]


class SelectionRequest(c.Structure):
    _fields_ = [("type", c.c_int), ("serial", c.c_ulong), ("send_event", c.c_int),
                ("display", c.c_void_p), ("owner", c.c_ulong), ("requestor", c.c_ulong),
                ("selection", c.c_ulong), ("target", c.c_ulong), ("property", c.c_ulong),
                ("time", c.c_ulong)]


class SelectionNotify(c.Structure):
    _fields_ = [field for field in SelectionRequest._fields_ if field[0] != "owner"]


class XEvent(c.Union):
    _fields_ = [("client", ClientMessage), ("request", SelectionRequest),
                ("selection", SelectionNotify), ("padding", c.c_long * 24)]


class X11:
    def __init__(self):
        require(os.environ.get("DISPLAY"), "runner did not supply DISPLAY")
        self.lib = x11_library("X11")
        self.xtest = x11_library("Xtst")
        w, d, i, u = c.c_ulong, c.c_void_p, c.c_int, c.c_uint
        for library, name, result, args in [
            (self.lib, "XOpenDisplay", d, [c.c_char_p]),
            (self.lib, "XDefaultRootWindow", w, [d]),
            (self.lib, "XCloseDisplay", i, [d]),
            (self.lib, "XFlush", i, [d]),
            (self.lib, "XSync", i, [d, i]),
            (self.lib, "XRaiseWindow", i, [d, w]),
            (self.lib, "XSetInputFocus", i, [d, w, i, w]),
            (self.lib, "XInternAtom", w, [d, c.c_char_p, i]),
            (self.lib, "XSendEvent", i, [d, w, i, c.c_long, c.POINTER(XEvent)]),
            (self.lib, "XCreateSimpleWindow", w, [d, w, i, i, u, u, u, w, w]),
            (self.lib, "XDestroyWindow", i, [d, w]),
            (self.lib, "XSetSelectionOwner", i, [d, w, w, w]),
            (self.lib, "XCheckTypedWindowEvent", i, [d, w, i, c.POINTER(XEvent)]),
            (self.lib, "XChangeProperty", i, [d, w, w, w, i, i, c.c_char_p, i]),
            (self.lib, "XMoveResizeWindow", i, [d, w, i, i, u, u]),
            (self.lib, "XStringToKeysym", w, [c.c_char_p]),
            (self.lib, "XKeysymToKeycode", c.c_ubyte, [d, w]),
            (self.lib, "XTranslateCoordinates", i, [d, w, w, i, i, c.POINTER(i), c.POINTER(i), c.POINTER(w)]),
            (self.lib, "XQueryPointer", i, [d, w, c.POINTER(w), c.POINTER(w),
                                           c.POINTER(i), c.POINTER(i), c.POINTER(i), c.POINTER(i), c.POINTER(u)]),
            (self.xtest, "XTestFakeKeyEvent", i, [d, u, i, w]),
            (self.xtest, "XTestFakeButtonEvent", i, [d, u, i, w]),
            (self.xtest, "XTestFakeMotionEvent", i, [d, i, i, i, w]),
        ]:
            function = getattr(library, name)
            function.argtypes, function.restype = args, result
        self.display = self.lib.XOpenDisplay(None)
        require(self.display, "could not open runner X display")

    def close(self):
        self.lib.XCloseDisplay(self.display)

    def find(self, pid, title="Pantheon · Synthetic fixture"):
        try:
            tree = command("xwininfo", "-root", "-tree")
            for line in tree.splitlines():
                if title not in line:
                    continue
                match = re.search(r"(0x[\da-f]+)", line)
                if match and re.search(rf"=\s*{pid}\s*$", command("xprop", "-id", match[1], "_NET_WM_PID")):
                    return int(match[1], 16)
        except (subprocess.SubprocessError, OSError):
            return None
        return None

    def resize(self, window, width, height):
        # A client can already have a title and PID before the WM maps it.
        eventually(lambda: command("xwininfo", "-id", hex(window)),
                   lambda info: "Map State: IsViewable" in info,
                   "cannot focus fixture: X11 window did not become viewable")
        root, _ = self.client_geometry(window)
        require(root[0] >= width and root[1] >= height, "runner output cannot fit the requested viewport")
        # Gamescope presents a smaller base plane centered in the output.
        # Keep the X11 client origin at that same position for XTest and capture.
        x = (root[0] - width) // 2
        y = (root[1] - height) // 2
        self.lib.XMoveResizeWindow(self.display, window, x, y, width, height)
        self.lib.XRaiseWindow(self.display, window)
        self.lib.XSetInputFocus(self.display, window, 2, 0)
        self.lib.XSync(self.display, 0)

    def client_geometry(self, window):
        def dimensions(id_):
            match = re.search(r"Width:\s*(\d+)\s+Height:\s*(\d+)", command("xwininfo", "-id", hex(id_)))
            require(match, "could not measure X11 window dimensions")
            return tuple(map(int, match.groups()))
        root = self.lib.XDefaultRootWindow(self.display)
        return dimensions(root), (*self.point(window, 0, 0), *dimensions(window))

    def request_close(self, window):
        event = XEvent()
        event.client = ClientMessage(33, 0, 1, self.display, window,
            self.lib.XInternAtom(self.display, b"WM_PROTOCOLS", 0), 32,
            ClientMessageData((c.c_long * 5)(self.lib.XInternAtom(self.display, b"WM_DELETE_WINDOW", 0), 0)))
        require(self.lib.XSendEvent(self.display, window, False, 0, c.byref(event)), "X11 close request failed")
        self.lib.XSync(self.display, False)

    def drop_file(self, window, x, y, path):
        """Offer a real text/uri-list selection to the GPUI platform file-drop path."""
        self.move_in_client(window, x, y)
        root = self.lib.XDefaultRootWindow(self.display)
        source = self.lib.XCreateSimpleWindow(self.display, root, 0, 0, 1, 1, 0, 0, 0)

        def atom(name):
            return self.lib.XInternAtom(self.display, name, False)

        def send(event):
            require(self.lib.XSendEvent(self.display, window, False, 0, c.byref(event)),
                    "X11 file drop event failed")
            self.lib.XFlush(self.display)

        def message(name, *values):
            event = XEvent()
            event.client = ClientMessage(33, 0, 1, self.display, window, atom(name), 32,
                                         ClientMessageData((c.c_long * 5)(source, *values)))
            send(event)

        event = XEvent()
        try:
            selection, uri_list = atom(b"XdndSelection"), atom(b"text/uri-list")
            self.lib.XSetSelectionOwner(self.display, selection, source, 0)
            message(b"XdndEnter", 5 << 24, uri_list)
            root_x, root_y = self.point(window, x, y)
            message(b"XdndPosition", 0, (root_x << 16) | root_y, 0, atom(b"XdndActionCopy"))
            eventually(lambda: self.lib.XCheckTypedWindowEvent(self.display, source, 30, c.byref(event)),
                       bool, "GPUI did not request the offered file")
            request = event.request
            require(request.requestor == window and request.selection == selection
                    and request.target == uri_list and request.property, "unexpected file selection request")
            data = (path.as_uri() + "\r\n").encode()
            self.lib.XChangeProperty(self.display, window, request.property, uri_list, 8, 0, data, len(data))
            reply = XEvent()
            reply.selection = SelectionNotify(31, 0, 1, self.display, window, selection,
                                              uri_list, request.property, request.time)
            send(reply)
            message(b"XdndDrop")
            finished = atom(b"XdndFinished")
            eventually(lambda: self.lib.XCheckTypedWindowEvent(self.display, source, 33, c.byref(event))
                       and event.client.message_type == finished, bool, "GPUI did not finish the drop")
        finally:
            self.lib.XDestroyWindow(self.display, source)
            self.lib.XFlush(self.display)

    def mapped(self, window):
        state = command("xwininfo", "-id", hex(window))
        return "Map State: IsViewable" in state

    def point(self, window, x, y):
        px, py, child = c.c_int(), c.c_int(), c.c_ulong()
        require(self.lib.XTranslateCoordinates(self.display, window, self.lib.XDefaultRootWindow(self.display),
                x, y, c.byref(px), c.byref(py), c.byref(child)), "X11 coordinate translation failed")
        return px.value, py.value

    def move(self, x, y):
        self.xtest.XTestFakeMotionEvent(self.display, -1, x, y, 0)
        self.lib.XFlush(self.display)

    def move_in_client(self, window, x, y):
        def at_target(point):
            return point is not None and abs(point[0] - x) <= 1 and abs(point[1] - y) <= 1

        # The libei and direct XTest paths use different origins. Gamescope
        # can switch between them when a newly mapped client takes focus.
        target = (x, y)
        deadline = time.monotonic() + 3
        last = None
        while time.monotonic() < deadline:
            root = self.point(window, x, y)
            positions = (target, root) if os.environ.get("GAMESCOPE_WAYLAND_DISPLAY") else (root,)
            for position in dict.fromkeys(positions):
                self.move(*position)
                try:
                    last = eventually(lambda: self.pointer_in_client(window), at_target,
                                      "XTest motion did not arrive", seconds=0.35)
                    return
                except Unavailable:
                    last = self.pointer_in_client(window)
        raise Unavailable(f"XTest pointer did not reach client coordinates {x}, {y} (observed {last})")

    def pointer_in_client(self, window):
        root, child = c.c_ulong(), c.c_ulong()
        root_x, root_y, x, y = (c.c_int() for _ in range(4))
        state = c.c_uint()
        if self.lib.XQueryPointer(self.display, window, c.byref(root), c.byref(child),
                                  c.byref(root_x), c.byref(root_y), c.byref(x), c.byref(y), c.byref(state)):
            return x.value, y.value
        return None

    def button(self, down, number=1):
        self.xtest.XTestFakeButtonEvent(self.display, number, down, 0)
        self.lib.XFlush(self.display)

    def _keycode(self, name):
        code = self.lib.XKeysymToKeycode(self.display, self.lib.XStringToKeysym(name.encode()))
        require(code, f"X11 keysym not present: {name}")
        return code

    def key_edge(self, name, down):
        self.xtest.XTestFakeKeyEvent(self.display, self._keycode(name), down, 0)
        self.lib.XFlush(self.display)

    def key(self, name, *modifiers):
        ids = [self._keycode(key) for key in (*modifiers, name)]
        for key in ids:
            self.xtest.XTestFakeKeyEvent(self.display, key, True, 0)
        for key in reversed(ids):
            self.xtest.XTestFakeKeyEvent(self.display, key, False, 0)
        self.lib.XFlush(self.display)

    def type_ascii(self, value):
        special = {" ": "space", ".": "period", "-": "minus", ",": "comma", "/": "slash"}
        for char in value:
            if char == "\n":
                self.key("Return", "Shift_L")
            elif char == ":":
                self.key("semicolon", "Shift_L")
            elif "A" <= char <= "Z":
                self.key(char.lower(), "Shift_L")
            else:
                name = special.get(char, char)
                require(len(char) == 1 and char.isascii(), "fixture input is outside the XTest type alphabet")
                self.key(name)


def apply_rect(anchor):
    left, top, right, bottom = [value / 64 for value in anchor["rect"]]
    require(right > left and bottom > top, "observed anchor has no area")
    return left, top, right, bottom


class Window:
    def __init__(self, runner, first=False, gate=False, private=None, boot_error=False,
                 socket_port=None, archie_palette=None, fork_quota=False, feed=None, native_plugins=False):
        self.runner = runner
        self.ids = runner.x11
        self.private = private or Path(tempfile.mkdtemp(prefix="gpui-window-", dir=runner.private))
        self.observe = self.private / "observed.json"
        self.gate = self.private / "release"
        self.observe.unlink(missing_ok=True)
        env = {**os.environ, "LC_ALL": "C.UTF-8", "TZ": "UTC", "HERMES_GPUI_PARITY_FIXTURE": "1",
               "HERMES_GPUI_STREAM_GATE": str(self.gate) if gate else ""}
        self.failure_gate = self.private / "startup-failure"
        if boot_error:
            self.failure_gate.touch()
            env["HERMES_GPUI_STARTUP_FAILURE"] = str(self.failure_gate)
        if native_plugins:
            env["PARITY_NATIVE_PLUGIN_FIXTURES"]=str(Path(__file__).resolve().parents[1]/"tests/fixtures")
            env["PARITY_NATIVE_PROBE_ONLY"]="1"
        if socket_port is not None:
            env["HERMES_GPUI_FIXTURE_SOCKET_PORT"] = socket_port
        if feed:
            env["HERMES_FORK_UPDATE_FEED"] = feed
        if fork_quota:
            env["HERMES_GPUI_FIXTURE_QUOTA"] = "1"
        if archie_palette is not None:
            home = self.private / "home"
            palette = home / ".local/share/wal-glass/palette.json"
            palette.parent.mkdir(parents=True)
            palette.write_text(json.dumps(archie_palette))
            env["HOME"] = str(home)
        # XTest and geometry use this runner's X11 server, including under Gamescope.
        env.pop("WAYLAND_DISPLAY", None)
        self.proc = subprocess.Popen([
            str(runner.binary), "--fixture-first-run" if first else "--fixture",
            "--state-dir", str(self.private / "state"), "--observe-fixture", str(self.observe),
            *runner.extra,
        ], env=env,
            stdin=subprocess.DEVNULL, start_new_session=True)
        try:
            self.window = eventually(lambda: self.ids.find(self.proc.pid), bool, "GPUI X11 client did not map")
            self.resize("wide")
        except BaseException:
            self.stop()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.stop()

    def stop(self):
        self.gate.touch()
        if self.proc.poll() is None and hasattr(self, "window"):
            try:
                if self.ids.mapped(self.window):
                    self.ids.key("q", "Control_L")
            except subprocess.SubprocessError:
                pass
        try:
            self.proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            os.killpg(self.proc.pid, signal.SIGTERM)
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
                self.proc.wait()

    def read(self):
        if self.proc.poll() is not None:
            raise Unavailable(f"GPUI fixture exited with {self.proc.returncode}")
        try:
            return json.loads(self.observe.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return None

    def wait(self, condition, reason):
        return eventually(self.read, condition, reason)

    def state(self, **fields):
        try:
            return self.wait(lambda frame: all(frame["state"].get(key) == value for key, value in fields.items()),
                             "GPUI state did not reach requested values: " + ", ".join(fields))
        except Unavailable as error:
            frame = self.read() or {}
            seen = {key: (frame.get("state") or {}).get(key) for key in fields}
            raise Unavailable(f"{error}; wanted {fields}, last saw {seen}") from None

    def resize(self, view):
        self.viewport = self.runner.contract["viewports"][view]
        self.ids.resize(self.window, *self.viewport)
        self.wait(lambda frame: frame["viewport"] == self.viewport, "client viewport did not resize")

    def click(self, name, from_edge=None):
        frame = self.wait(lambda frame: name in frame["anchors"] and at_rest(frame),
                          f"control {name} not painted at rest")
        left, top, right, bottom = apply_rect(frame["anchors"][name])
        if from_edge:
            x, y = left + from_edge[0], top + from_edge[1]
        else:
            x, y = (left + right) / 2, (top + bottom) / 2
        self.ids.move_in_client(self.window, round(x), round(y))
        self.ids.button(True)
        self.ids.button(False)

    def right_click(self, name):
        frame = self.wait(lambda frame: name in frame["anchors"] and at_rest(frame),
                          f"control {name} not painted at rest")
        left, top, right, bottom = apply_rect(frame["anchors"][name])
        x, y = (left + right) / 2, (top + bottom) / 2
        self.ids.move_in_client(self.window, round(x), round(y))
        self.ids.button(True, 3)
        self.ids.button(False, 3)

    def ready(self):
        return self.state(boot="ready", overlay=None)

    def submit(self, keyboard=False):
        self.wait(lambda frame: frame["state"]["overlay"] is None,
                  "an overlay still covers the composer before the draft click")
        if keyboard:
            self.ids.key("l", "Control_L")
        else:
            self.click("draft")
        self.wait(lambda frame: overlay_closed_at(frame, "draft", "textbox"),
                  "the composer input did not focus the uncovered editor")
        self.ids.type_ascii(self.runner.content["prompt"])
        self.state(draft=self.runner.content["prompt"])
        self.ids.key("Return")

    def settled(self):
        return self.wait(lambda frame: len(self.replies(frame)) == 1 and not frame["state"]["running"]
                         and bool(frame["state"]["session"]), "the transcript did not settle")

    def replies(self, frame):
        return [text for role, text in frame["state"]["messages"]
                if role == "assistant" and self.runner.content["tail"] in text]

    def png(self, path):
        return screenshot(path, self.viewport, self.window,
                          lambda: self.ids.client_geometry(self.window), self.runner.compositor)

    def capture(self, scene, checks, ready=None):
        contract = self.runner.contract["scenes"][scene]
        require(set(checks) == set(contract[2]) and all(checks.values()), f"missing checks for {scene}")
        require(self.viewport == self.runner.contract["viewports"][contract[0]], "wrong capture viewport")
        self.ids.move(0, 0)

        def observe():
            frame = self.read()
            if frame is None or frame["viewport"] != self.viewport or (ready and not ready(frame)):
                return None
            result = {}
            for key in contract[1]:
                anchor = frame["anchors"].get(key)
                if anchor is None:
                    return None
                apply_rect(anchor)
                result[key] = anchor
            return result

        temporary = self.private / "capture.png"
        first = self.private / "first.png"
        end = time.monotonic() + 10
        while time.monotonic() < end:
            before = observe()
            if before is None:
                time.sleep(0.06)
                continue
            first_pixels = self.png(first)
            time.sleep(0.13)
            second_pixels = self.png(temporary)
            if before == observe() and first_pixels == second_pixels:
                output = self.runner.output
                shutil.copyfile(temporary, output / f"{scene}.png")
                # The live probe carries syntax colors for the draft journey.
                # The shared frame contract describes only geometry and rendered text.
                for anchor in before.values():
                    if anchor["text"] is not None:
                        anchor["text"].pop("syntaxColors", None)
                (output / f"{scene}.json").write_text(json.dumps({
                    "viewport": self.viewport, "anchors": before, "checks": checks
                }, ensure_ascii=False) + "\n", encoding="utf-8")
                self.runner.recorded.add(scene)
                return
        raise Unavailable(f"could not capture two identical frames with stable observations for {scene}")


class Runner:
    def __init__(self, args):
        self.binary = args.binary.resolve(strict=True)
        self.extra = args.extra
        self.intro_only = args.intro_only
        self.scene = args.scene
        self.exercise_intro_controls = args.exercise_intro_controls
        self.compositor = args.compositor_command
        self.transcript_highlighting = False
        if args.portal_assets:
            assets = args.portal_assets.resolve(strict=True)
            self.extra.extend(["--portal-assets", str(assets)])
            self.transcript_highlighting = (assets / "transcript-highlight.mjs").is_file()
        self.output = Path(os.environ["PARITY_OUTPUT"])
        self.private = Path(os.environ["PARITY_PRIVATE"])
        self.contract = json.loads(Path(os.environ["PARITY_CONTRACT"]).read_text(encoding="utf-8"))
        self.content = json.loads(Path(os.environ["PARITY_CONTENT"]).read_text(encoding="utf-8"))
        self.recorded = set()
        self.errors = []
        if self.scene is not None:
            require(self.scene in self.contract["scenes"], "selected draft scene is missing from the contract")
            require(not any(path.suffix in (".png", ".json") and path.name != "run.json"
                            for path in self.output.iterdir()), "focused capture needs a fresh output directory")
            manifest = self.output / "run.json"
            if manifest.is_file():
                run = json.loads(manifest.read_text(encoding="utf-8"))
                require(run.get("producer") == "native" and run.get("scene") in (None, self.scene),
                        "focused capture does not match the runner's native manifest")
                if run.get("scene") != self.scene:
                    run["scene"] = self.scene
                    manifest.write_text(json.dumps(run, ensure_ascii=False) + "\n", encoding="utf-8")
        self.x11 = X11()

    def run(self, case, *args):
        try:
            case(self, *args)
        except (Unavailable, CaptureError, OSError, KeyError, TypeError, subprocess.SubprocessError) as error:
            detail = "/".join(map(str, (case.__name__, *args)))
            self.errors.append(f"{detail}: {error}")


def observed_button(frame, id_, name):
    ax = frame["anchors"].get(id_, {}).get("ax")
    return ax and ax["role"] == "button" and ax["name"] == name and not ax["disabled"]


def focused(frame, id_, value=True):
    ax = frame["anchors"].get(id_, {}).get("ax")
    return ax and ax["role"] == "textbox" and ax["focused"] is value


def overlay_closed_at(frame, anchor, role="button"):
    state, anchors = frame["state"], frame["anchors"]
    control = anchors.get(anchor, {}).get("ax")
    return (state["overlay"] is None and state["overlayFocused"] is False and "dialog" not in anchors
            and control and control["role"] == role and control["focused"] is True)


def intro_layout(frame, stage_id):
    anchors = frame["anchors"]
    if not all(key in anchors for key in ("rail", "sidebar", stage_id)):
        return False
    rail, sidebar, stage = (anchors[key]["rect"] for key in ("rail", "sidebar", stage_id))
    bottom = frame["viewport"][1] * 64
    return (rail[0] == rail[1] == 0 and rail[3] == bottom
            and rail[2] <= sidebar[0] < sidebar[2] == stage[0]
            and 0 <= sidebar[1] < stage[1] < stage[3] == sidebar[3] <= bottom)



def assert_rail_alignment(frame):
    anchors = frame["anchors"]
    left, _, right, _ = apply_rect(anchors["rail"])
    require(right - left == 56, f"expected a 56 px rail, measured {right - left}")
    center = (left + right) / 2
    mark_left, _, mark_right, _ = apply_rect(anchors["windowMark"])
    mark_center = (mark_left + mark_right) / 2
    require(abs(mark_center - center) <= 1, f"mark center {mark_center} differs from rail center {center}")
    buttons = ("rail-chat", "nav-agents", "nav-connections", "nav-capabilities", "nav-library",
               "nav-routines", "rail-updates", "rail-notifications", "rail-status", "rail-settings")
    for key in buttons:
        button_left, _, button_right, _ = apply_rect(anchors[key])
        require(abs((button_left + button_right) / 2 - mark_center) <= 1,
                f"{key} and window mark have different horizontal centers")


def streaming(runner):
    with Window(runner, first=True, gate=True) as w:
        def welcome_visible(frame):
            state, anchors = frame["state"], frame["anchors"]
            return (state["boot"] == "welcome" and state["welcomeStep"] == "places" and state["portalIcons"]
                    and all(key in anchors for key in ("welcome-heading", "welcome-action", "footer-approval"))
                    and "usage-offer" not in anchors
                    and intro_layout(frame, "welcome"))

        def compact_empty(frame):
            state, anchors = frame["state"], frame["anchors"]
            return (state["boot"] == "ready" and not state["messages"] and state["draft"] == ""
                    and state["compact"] and state["landingModel"] == "mock-model"
                    and "compact-input-row" in anchors and "composer" in anchors
                    and all(key in anchors for key in ("composer-approval", "composer-effort"))
                    and not USAGE_OFFER_ANCHORS & anchors.keys()
                    and state["approvalMode"] == "off" and state["effort"] == "medium"
                    and "welcome" not in anchors and focused(frame, "draft")
                    and intro_layout(frame, "chat")
                    and anchors["chat"]["rect"] == welcome["anchors"]["welcome"]["rect"])

        welcome = w.wait(welcome_visible, "the first-time places surface or reference icon pack did not paint")
        assert_rail_alignment(welcome)
        w.capture("welcome", {"welcomeVisible": welcome_visible(welcome)}, ready=welcome_visible)
        w.ids.key("Escape")
        empty = w.wait(compact_empty, "Escape did not reveal and focus the compact empty chat")
        w.capture("empty", {"noMessages": not empty["state"]["messages"],
                            "compactComposer": compact_empty(empty)}, ready=compact_empty)
        if runner.intro_only:
            if runner.exercise_intro_controls:
                exercise_intro_controls(w)
            return
        w.submit()
        partial = w.wait(lambda f: f["state"]["stream"] == runner.content["partial"] and
                         observed_button(f, "stop", "Stop") and f["anchors"].get("reply", {}).get("text"),
                         "partial stream/Stop not painted")
        w.capture("stream", {"partial": partial["anchors"]["reply"]["text"]["value"] == runner.content["partial"],
                             "tailAbsent": not w.replies(partial), "stopAccessible": observed_button(partial, "stop", "Stop")})
        w.gate.touch()
        settled = w.settled()
        w.capture("complete", {"singleReply": len(w.replies(settled)) == 1,
                               "stopGone": "stop" not in settled["anchors"]})


def exercise_intro_controls(w):
    def wait_open(mode, *controls, **expected):
        def painted_with_focus(frame):
            state, anchors = frame["state"], frame["anchors"]
            if (state["overlay"] != mode or state["windowActive"] is not True or state["overlayFocused"] is not True
                    or not focused(frame, "draft", False) or "dialog" not in anchors
                    or any(state[key] != value for key, value in expected.items())):
                return False
            left, top, right, bottom = apply_rect(anchors["dialog"])
            for control in controls:
                if control not in anchors:
                    return False
                x1, y1, x2, y2 = apply_rect(anchors[control])
                if not (left <= (x1 + x2) / 2 < right and top <= (y1 + y2) / 2 < bottom):
                    return False
            return True

        w.wait(painted_with_focus, f"{mode} menu or its controls did not paint with focus inside"
               + (f" and state {expected}" if expected else ""))

    def wait_placement(trigger, align, width):
        def above_trigger(frame):
            anchors = frame["anchors"]
            if "dialog" not in anchors or trigger not in anchors:
                return False
            left, top, right, bottom = apply_rect(anchors["dialog"])
            x1, y1, x2, _ = apply_rect(anchors[trigger])
            expected_left = x1 if align == "start" else x2 - width
            expected_left = max(8, min(expected_left, frame["viewport"][0] - width - 8))
            return (abs(bottom - (y1 - 8)) <= 1 and abs(left - expected_left) <= 1
                    and abs(right - left - width) <= 1 and top >= 8)

        w.wait(above_trigger, f"menu did not align {align} above {trigger} with an 8 px gap")

    def wait_closed(anchor, reason, role="button", **expected):
        w.wait(lambda f: overlay_closed_at(f, anchor, role)
               and all(f["state"][key] == value for key, value in expected.items()), reason)

    def escape_to(anchor, reason, role="button", **expected):
        w.ids.key("Escape")
        wait_closed(anchor, reason, role, **expected)

    w.click("composer-approval")
    wait_open("approval", "approval-choice-Manual", "approval-choice-Smart", "approval-choice-Off")
    escape_to("draft", "Escape from approval did not return to the unchanged draft", "textbox",
              approvalMode="off", draft="")
    w.click("footer-approval")
    wait_open("approval", "approval-choice-Manual")
    escape_to("footer-approval", "Escape from footer approval did not restore its trigger",
              approvalMode="off", draft="")
    w.ids.key("Return")
    wait_open("approval", "approval-choice-Smart")
    wait_placement("footer-approval", "end", 288)
    w.click("approval-choice-Smart")
    wait_closed("footer-approval", "footer approval did not commit Smart and restore its trigger",
                approvalMode="smart", draft="")
    w.click("composer-approval")
    wait_open("approval", "approval-choice-Manual")
    wait_placement("composer-approval", "start", 288)
    w.click("approval-choice-Manual")
    wait_closed("draft", "approval did not commit and return to the draft", "textbox", approvalMode="manual", draft="")
    w.ids.key("x")
    wait_closed("draft", "the restored draft did not accept typing after approval", "textbox",
                approvalMode="manual", draft="x", session=None)
    w.ids.key("BackSpace")
    wait_closed("draft", "the restored draft did not accept Backspace", "textbox", draft="", session=None)

    w.click("composer-effort")
    wait_open("reasoning", "effort-choice-Med", "effort-choice-High")
    wait_placement("composer-effort", "end", 208)
    escape_to("draft", "Escape from reasoning did not return to the unchanged draft", "textbox",
              effort="medium", draft="")
    w.click("composer-effort")
    wait_open("reasoning", "effort-choice-High")
    w.click("effort-choice-High")
    wait_open("reasoning", "effort-choice-High", effort="high", session=None, draft="")
    w.ids.key("Up")
    w.ids.key("Return")
    wait_open("reasoning", "effort-choice-Med", effort="medium")
    w.click("effort-choice-High")
    wait_open("reasoning", "effort-choice-High", effort="high")
    w.click("footer-approval")
    wait_closed("draft", "clicking footer approval did not dismiss reasoning and restore the draft", "textbox",
                effort="high", approvalMode="manual", draft="")
    w.click("footer-approval")
    wait_open("approval", "approval-choice-Manual")
    w.click("composer-approval")
    wait_closed("footer-approval", "clicking composer approval did not dismiss the footer menu and restore its trigger",
                approvalMode="manual", draft="")
    w.click("composer-approval")
    wait_open("approval", "approval-choice-Manual")
    w.click("composer-effort")
    wait_closed("draft", "clicking reasoning did not dismiss composer approval and restore the draft", "textbox",
                effort="high", approvalMode="manual", draft="")
    w.click("composer-effort")
    wait_open("reasoning", "effort-choice-High", effort="high")
    escape_to("draft", "Escape after switching back to reasoning did not restore the draft", "textbox",
              effort="high", draft="")

    # Pantheon native never offers usage-stats sharing, though the fixture's
    # gateway still reports an undecided consent.
    w.wait(lambda f: not USAGE_OFFER_ANCHORS & f["anchors"].keys(), "the usage-stats offer painted in the sidebar")
    w.click("rail-notifications")
    wait_open("tray")
    w.wait(lambda f: not USAGE_OFFER_ANCHORS & f["anchors"].keys(), "the usage-stats offer painted in the tray")
    escape_to("rail-notifications", "Escape from the tray did not restore the bell", session=None, draft="")
    w.submit()
    w.gate.touch()
    session = w.settled()["state"]["session"]
    w.wait(lambda f: f["state"]["effort"] == "high"
           and observed_button(f, "composer-effort", "Reasoning effort: High"),
           "the admitted session did not retain High with an enabled effort trigger")
    w.click("composer-effort")
    wait_open("reasoning", "effort-choice-Low", effort="high", session=session)
    w.click("effort-choice-Low")
    wait_open("reasoning", "effort-choice-Low", effort="low", session=session)
    escape_to("draft", "Escape after editing session effort did not restore the draft", "textbox",
              effort="low", session=session, draft="")
    print("Intro controls exercised by XTest: menu placement and switching, focus restoration, approval, "
          "stay-open draft and session effort, and no usage-stats offer")


def draft_observed(frame, text, has_focus, at_end=False):
    state, anchors = frame["state"], frame["anchors"]
    painted_text = anchors.get("draft", {}).get("text")
    end = len(text.encode("utf-8"))
    return (state["windowActive"] is True and state["dark"] is True and state["portal"] is True
            and state["overlay"] is None and state["compact"] is False
            and state["draft"] == text and painted_text and painted_text["value"] == text
            and focused(frame, "draft", has_focus)
            and (not at_end or state["draftSelectionBytes"] == [end, end])
            and "composer" in anchors)


def draft_checkpoint(w, scene, checks, ready):
    target = w.runner.scene
    if target is None or target == scene:
        w.capture(scene, checks, ready=ready)
    return target == scene


def draft_lifecycle(runner):
    with Window(runner) as w:
        w.state(boot="ready", overlay=None, dark=True, portal=True, portalIcons=True)
        w.submit()
        w.settled()
        content = runner.content
        response = f'{content["partial"]}\n\n{content["tail"]}\n\n```sh\n{content["code"]}\n```'
        w.state(sessionModel="mock-model", messages=[["user", content["prompt"]], ["assistant", response]])

        def transcript_painted(frame):
            anchors = frame["anchors"]
            code = anchors.get("code", {}).get("text") or {}
            return ("turn-duration" in anchors and code.get("value") == content["code"]
                    and (not runner.transcript_highlighting or len(code.get("syntaxColors", [])) > 1))

        w.wait(transcript_painted, "the elapsed badge or prepared syntax colors did not paint")
        w.click("draft")
        expected = runner.content["draft"]
        w.ids.type_ascii(expected)
        def draft_focused(frame):
            return draft_observed(frame, expected, True) and transcript_painted(frame)

        at_draft = w.wait(draft_focused, "the typed draft was not painted in the focused expanded editor")
        start_rect = at_draft["anchors"]["composer"]["rect"]
        if draft_checkpoint(w, "draft-focused", {"editorFocused": focused(at_draft, "draft"),
                                                  "expandedDraft": at_draft["state"]["compact"] is False},
                            lambda f: draft_focused(f) and f["anchors"]["composer"]["rect"] == start_rect):
            return
        w.click("reply")

        def draft_blurred(frame):
            return (draft_observed(frame, expected, False) and transcript_painted(frame)
                    and frame["anchors"]["composer"]["rect"] == start_rect)

        blurred = w.wait(draft_blurred, "clicking the reply did not blur the editor with its draft and dock intact")
        if draft_checkpoint(w, "draft-blurred", {"editorBlurred": focused(blurred, "draft", False),
                                                  "geometryHeld": blurred["anchors"]["composer"]["rect"] == start_rect,
                                                  "draftPreserved": blurred["state"]["draft"] == expected},
                            draft_blurred):
            return
        w.click("draft", (4, 8))
        before_suffix = w.wait(lambda f: draft_observed(f, expected, True, at_end=True),
                               "pointer refocus did not put a collapsed caret at the end of the unchanged draft")
        suffix = " tail"
        w.ids.type_ascii(suffix)

        def draft_refocused(frame):
            return draft_observed(frame, expected + suffix, True, at_end=True) and transcript_painted(frame)

        refocused = w.wait(draft_refocused, "typing after refocus did not append the suffix and leave the caret at the end")
        if draft_checkpoint(w, "draft-refocused", {
            "editorFocused": focused(refocused, "draft"),
            "typedAtEnd": refocused["state"]["draft"] == before_suffix["state"]["draft"] + suffix,
        }, draft_refocused):
            return
        w.ids.key("k", "Control_L")
        palette = w.wait(lambda f: f["state"]["overlay"] == "palette" and focused(f, "paletteInput"),
                         "keyboard palette did not focus its search input")
        (runner.private / "palette-inventory.json").write_text(
            json.dumps(palette["state"]["paletteInventory"], ensure_ascii=False) + "\n", encoding="utf-8")
        w.capture("palette", {"keyboardOpened": palette["state"]["overlay"] == "palette",
                              "inputFocused": focused(palette, "paletteInput")})
        w.ids.key("Escape")
        w.state(overlay=None, draft=expected + " tail")


def persistent_footer(w, page, opened):
    anchors = opened["anchors"]
    for key in ("statusWorkspace", "footer-approval", "statusToggle"):
        left, top, right, bottom = apply_rect(anchors[key])
        width, height = w.viewport
        require(width - 200 <= left < right <= width and height - 40 <= top < bottom <= height,
                f"{page}: {key} did not paint in the window footer")
    w.click("footer-approval")
    menu = w.state(overlay="approval")
    require(menu["anchors"]["page"]["rect"] == anchors["page"]["rect"],
            "approval menu replaced the underlying page")
    w.ids.key("Escape")
    w.state(overlay=page)


def overlay(runner, page):
    with Window(runner) as w:
        w.ready()
        w.submit()
        before = w.settled()
        w.click("nav-" + page)
        opened = w.wait(lambda f: f["state"]["overlay"] == page and f["state"]["pageLoaded"]
                        and observed_button(f, "close", "Close"), "page contents or close unavailable")
        if page == "library":
            w.click("library-Images")
            w.state(libraryCollection="Images")
            w.click("library-All")
            opened = w.state(libraryCollection="All")
        box = apply_rect(opened["anchors"]["page"])
        close = apply_rect(opened["anchors"]["close"])
        inside = box[0] <= close[0] < close[2] <= box[2] and box[1] <= close[1] < close[3] <= box[3]
        other = [apply_rect(anchor) for key, anchor in opened["anchors"].items() if key != "close" and
                 anchor["ax"] and key.startswith("page-control-")]
        clear = inside and not any(a[0] < close[2] and a[2] > close[0] and a[1] < close[3] and a[3] > close[1] for a in other)
        w.capture("overlay-" + page, {"sameChat": before["state"]["session"] == opened["state"]["session"]
                                      and before["anchors"]["chat"]["rect"] == opened["anchors"]["chat"]["rect"],
                                      "closeClear": clear})
        persistent_footer(w, page, opened)
        if page == "capabilities":
            w.click("inventory-skills")
            w.wait(lambda f: f["state"]["management"]["skillsSelected"], "Skills inventory did not open")
            w.click("inventory-search")
            w.ids.type_ascii("calendar")
            w.wait(lambda f: f["state"]["management"]["inventorySearch"] == "calendar",
                   "inventory search did not accept XTest typing")
        if page in {"connections", "agents", "routines"}:
            trigger = {"connections": "add-mcp", "agents": "new-agent", "routines": "new-routine"}[page]
            w.click(trigger)
            w.wait(lambda f: f["state"]["management"]["managementEditor"], f"{page} editor did not open")
            if page == "routines" and "management-instructions" not in w.read()["anchors"]:
                w.click("management-script-only")
            fields = [
                ("management-name", {"connections": "parity", "agents": "parity-agent",
                                     "routines": "Parity routine"}[page]),
                ("management-detail", {"connections": "http://example.invalid/mcp",
                                       "routines": "every 1h"}.get(page, "")),
                ("management-instructions", "Review the synthetic checklist" if page == "routines" else ""),
            ]
            for index, (anchor, value) in enumerate(fields):
                if value:
                    w.click(anchor)
                    w.ids.type_ascii(value)
                    w.wait(lambda f: f["state"]["management"]["managementFields"][index] == value,
                           f"{page} field {anchor} did not accept XTest typing")
            w.click("management-save")
            def saved(frame):
                state = frame["state"]["management"]
                if state["managementEditor"]:
                    return False
                if page == "connections":
                    return "parity" in state["connectedNames"]
                if page == "agents":
                    return "parity-agent" in state["agentNames"]
                return observed_button(frame, "routine-row-0", "Parity routine")
            try:
                w.wait(saved, f"{page} did not reload the saved management entry")
            except Unavailable as error:
                raise Unavailable(f"{error}: {w.read()['state']['management']}") from error
        if page == "capabilities":
            w.ids.key("Escape")
        else:
            w.click("close")
        closed = w.state(overlay=None, session=before["state"]["session"])
        if page == "capabilities":
            w.capture("overlay-return", {"escapeDismissed": "page" not in closed["anchors"],
                                         "singleReply": len(w.replies(closed)) == 1,
                                         "sameChat": closed["state"]["session"] == before["state"]["session"]})


def tile_boxes(frame):
    return [apply_rect(frame["anchors"][f"tile{index}"]) for index in (1, 2, 3)
            if f"tile{index}" in frame["anchors"]]


def assert_docked_tile_composers(frame, count=2):
    anchors = frame["anchors"]
    indices = [i for i in (1, 2, 3) if f"tileComposer{i}" in anchors]
    require(len(indices) == count, f"expected {count} empty tile composers")
    for index in indices:
        tile = apply_rect(anchors[f"tile{index}"])
        dock = apply_rect(anchors[f"tileComposer{index}"])
        require(tile[0] <= dock[0] < dock[2] <= tile[2] and abs(tile[3] - dock[3] - 12) <= 1,
                f"empty tile {index} composer is not 12 pixels from its tile floor: {dock}, {tile}")


def three_tiles(w):
    w.resize("tiling")
    w.ready()
    w.submit()
    w.settled()
    before = w.state(tabs=1)
    for _ in range(2):
        previous_session = before["state"]["session"]
        count = before["state"]["tabs"] + 1
        w.ids.key("Return", "Control_L", "Alt_L")
        before = w.wait(lambda f: f["state"]["tabs"] == count and f["state"]["session"]
                        and f["state"]["session"] != previous_session,
                        "new-tile shortcut did not create and activate a new session")
    return w.wait(lambda f: len(tile_boxes(f)) == 3, "three panes did not paint")


def layouts(runner):
    with Window(runner) as w:
        three_tiles(w)
        for name in ("grid", "columns", "master", "dwindle"):
            if name == "dwindle":
                w.resize("tiling-tall")
            w.click("layout-" + name)
            selected = w.state(layout=name)
            assert_docked_tile_composers(selected)
            w.capture("layout-" + name, {"selected": selected["state"]["layout"] == name,
                                         "threeVisibleTiles": len(tile_boxes(selected)) == 3})
        w.resize("tiling")
        w.click("layout-master")
        before = w.state(layout="master")
        w.click("flip")
        flipped = w.state(flipped=True)
        assert_docked_tile_composers(flipped)
        w.capture("layout-flipped", {"threeVisibleTiles": len(tile_boxes(flipped)) == 3,
                                     "flipChangedGeometry": tile_boxes(before) != tile_boxes(flipped)})
        w.click("flip")
        w.state(flipped=False)
        w.click("fullscreen")
        large = w.wait(lambda f: f["state"]["fullscreen"] is not None and "tile1" in f["anchors"],
                       "fullscreen tile did not occupy the viewport")
        assert_docked_tile_composers(large, count=1)
        area = lambda b: (b[2] - b[0]) * (b[3] - b[1])
        w.capture("layout-fullscreen", {"fullscreenChangedGeometry": area(tile_boxes(large)[0]) >
                                        max(map(area, tile_boxes(before)))})
        w.click("fullscreen")
        restored = w.state(fullscreen=None)
        require(tile_boxes(restored) == tile_boxes(before), "leaving fullscreen did not restore the tiles")


def layout_portrait(runner):
    with Window(runner) as w:
        three_tiles(w)
        w.click("layout-columns")
        w.resize("portrait")
        portrait = w.state(layout="columns")
        assert_docked_tile_composers(portrait)
        boxes = tile_boxes(portrait)
        stacked = len(boxes) == 3 and all(abs(a[0] - b[0]) < 2 and b[1] >= a[3] - 1 for a, b in itertools.pairwise(boxes))
        w.capture("layout-portrait", {"selected": portrait["state"]["layout"] == "columns",
                                      "threeVisibleTiles": len(boxes) == 3, "stacked": stacked})


def layout_sidebar(runner):
    with Window(runner) as w:
        three_tiles(w)
        w.click("layout-master")
        before = w.state(layout="master")
        sash = apply_rect(before["anchors"]["sidebar-sash"])
        x, y = round((sash[0]+sash[2])/2), round(sash[1]+150)
        w.ids.move_in_client(w.window, x, y)
        w.ids.button(True)
        for offset in range(8, 41, 8):
            w.ids.move_in_client(w.window, x + offset, y)
            time.sleep(0.035)
        w.ids.button(False)
        resized = w.wait(lambda f: apply_rect(f["anchors"]["sidebar"])[2] > apply_rect(before["anchors"]["sidebar"])[2] + 20,
                         "sidebar sash did not grow")
        assert_docked_tile_composers(resized)
        w.capture("layout-sidebar-resized", {"sidebarGrew": apply_rect(resized["anchors"]["sidebar"])[2] > apply_rect(before["anchors"]["sidebar"])[2] + 20,
                                              "threeVisibleTiles": len(tile_boxes(resized)) == 3})


def layout_workspaces(runner):
    with Window(runner) as w:
        three_tiles(w)
        w.click("tiling-menu-trigger")
        opened = w.state(overlay="tiling-menu")
        order = ("tiling-save", "tiling-workspaces", "tiling-retile")
        anchors = [apply_rect(opened["anchors"][name]) for name in order]
        require(all(first[3] <= second[1] for first, second in itertools.pairwise(anchors)),
                "tiling menu entries did not paint in Electron order")
        w.ids.key("Escape")
        w.wait(lambda f: overlay_closed_at(f, "tiling-menu-trigger"),
               "Escape did not return focus to Workspaces and tiling settings")
        w.click("tiling-menu-trigger")
        w.click("tiling-save")
        w.state(overlay=None)
        w.ids.key("o", "Control_L", "Alt_L")
        workspaces = w.state(overlay="workspaces")
        w.click("workspace-name-0")
        w.ids.key("a", "Control_L")
        w.ids.type_ascii("Parity workspace")
        w.state(workspaceNames=["Parity workspace"])
        w.capture("layout-workspaces", {"keyboardOpened": workspaces["state"]["overlay"] == "workspaces"})
        w.ids.key("Escape")
        w.state(overlay=None)
        w.click("layout-columns")
        w.state(layout="columns")
        w.ids.key("o", "Control_L", "Alt_L")
        w.click("restore-workspace-0")
        w.state(layout="grid", tabs=3, overlay=None)


def resize(runner):
    with Window(runner) as w:
        w.ready()
        w.submit()
        before = w.settled()
        before = w.wait(lambda f: f["anchors"].get("reply", {}).get("text"), "reply layout unavailable")
        lines = len(before["anchors"]["reply"]["text"]["lineRects"])
        w.resize("compact")
        after = w.wait(lambda f: len((f["anchors"].get("reply", {}).get("text") or {}).get("lineRects", [])) > lines,
                       "resized reply did not wrap to more lines")
        w.capture("resize-compact", {"actualWindowResized": before["viewport"] != after["viewport"],
                                    "replyRewrapped": len(after["anchors"]["reply"]["text"]["lineRects"]) > lines})


def theme(runner, mode):
    with Window(runner, archie_palette=runner.content["palette"] if mode == "archie" else None) as w:
        w.ready()
        w.ids.key("comma", "Control_L")
        w.state(overlay="appearance")
        w.click("theme-" + mode)
        w.ids.key("Escape")
        w.state(overlay=None)
        w.submit()
        w.settled()
        if mode == "archie":
            frame = w.state(archieGlass=True)
            w.capture("theme-archie", {"portalShell": frame["state"]["portal"],
                                       "archieGlass": frame["state"]["archieGlass"]})
            return
        if mode == "classic":
            frame = w.state(portal=False)
            w.capture("theme-classic", {"classicShell": not frame["state"]["portal"]
                                        and "rail" not in frame["anchors"]})
            return
        frame = w.state(dark=mode == "dark")
        w.capture(f"theme-portal-{mode}", {"portalShell": frame["state"]["portal"],
                                          mode: frame["state"]["dark"] == (mode == "dark")})


def draft_restore(runner):
    with Window(runner) as w:
        w.ready()
        w.click("draft")
        w.ids.type_ascii(runner.content["draft"])
        w.state(draft=runner.content["draft"])
        w.ids.key("w", "Control_L")
        closed = w.wait(lambda f: f["state"]["draft"] == "" and any(
            name.startswith("parked-draft-") for name in f["anchors"]), "closed draft did not park")
        key = next(name for name in closed["anchors"] if name.startswith("parked-draft-"))
        w.click(key)
        w.state(draft=runner.content["draft"])
        private = w.private
    with Window(runner, private=private) as restored:
        restored.state(boot="ready", draft=runner.content["draft"])
        restored.click("draft", (4, 8))
        restored.ids.type_ascii(" tail")
        restored.state(draft=runner.content["draft"] + " tail")


def boot_error(runner):
    with Window(runner, boot_error=True) as w:
        w.state(boot="offline")
        w.click("boot-details")
        expected = runner.content["error"] + "\n" + runner.content["errorDetail"]
        revealed = w.state(bootDetails=expected)
        w.capture("boot-error", {"fixtureError": revealed["state"]["bootDetails"] == expected,
                                 "retryAccessible": observed_button(revealed, "retry", "Retry")})
        w.failure_gate.unlink()
        w.click("retry")
        w.ready()


def reconnect(runner):
    directory = Path(tempfile.mkdtemp(prefix="reconnect-", dir=runner.private))
    python = runner.extra[runner.extra.index("--python") + 1] if "--python" in runner.extra else sys.executable
    server = subprocess.Popen([python, "-B", str(Path(__file__).with_name("fixture_socket.py")), str(directory)])
    try:
        port_file = directory / "port"
        eventually(lambda: port_file.exists() or server.poll() is not None, bool,
                   "loopback fixture WebSocket did not bind")
        require(server.poll() is None, f"loopback fixture WebSocket exited with {server.returncode}")
        with Window(runner, socket_port=port_file.read_text()) as w:
            w.ready()
            w.submit()
            session = w.settled()["state"]["session"]
            w.click("draft")
            draft = runner.content["draft"]
            w.ids.type_ascii(draft)
            w.state(draft=draft)
            (directory / "drop").touch()
            for marker in ("dropped", "dial-held"):
                eventually((directory / marker).exists, bool, f"WebSocket fixture did not report {marker}")
            waiting = w.wait(lambda f: f["state"]["boot"] == "reconnecting"
                             and f["anchors"].get("send", {}).get("ax", {}).get("disabled") is True,
                             "reconnecting did not keep the composer with Send disabled")
            require("statusWorkspace" in waiting["anchors"], "reconnecting lost the workspace label")
            w.capture("reconnecting", {"socketDropped": (directory / "dropped").exists(),
                                       "dialHeld": not (directory / "connected-2").exists(),
                                       "draftPreserved": waiting["state"]["draft"] == draft,
                                       "sendDisabled": waiting["anchors"]["send"]["ax"]["disabled"]})
            (directory / "release").touch()
            settled = w.wait(lambda f: f["state"]["boot"] == "ready" and len(w.replies(f)) == 1
                             and observed_button(f, "send", "Send"),
                             "replacement WebSocket did not restore the chat and enable Send")
            w.capture("reconnected", {"newSocket": (directory / "connected-2").exists(),
                                      "sameChat": settled["state"]["session"] == session,
                                      "draftPreserved": settled["state"]["draft"] == draft,
                                      "sendEnabled": observed_button(settled, "send", "Send")})
    finally:
        server.terminate()
        server.wait(timeout=5)


def fork_quota(runner):
    with Window(runner, first=True, fork_quota=True) as w:
        w.state(boot="welcome")
        w.ids.key("Escape")
        w.ready()
        labels = ["Claude Max", "OpenAI", "Claude 1", "Claude 2", "Antigravity CLI"]
        # OpenAI has no 5h window: it shows only its weekly value.
        remaining = ["Unknown / Unknown", "Unknown", "Unknown / Unknown", "Unknown / Unknown", "82% / 37%"]
        quota = w.wait(lambda f: f["state"]["quotaRows"] == [list(pair) for pair in zip(labels, remaining)]
                       and "quota" in f["anchors"],
                       "fork quota rows did not paint with the fixture values")
        w.click("model-pill")
        picker = w.wait(lambda f: f["state"]["overlay"] == "model-picker"
                        and focused(f, "modelPicker") and "model-option-Mock Model" in f["anchors"],
                        "model pill did not open and focus the catalog search")
        w.capture("fork-quota", {"scriptedQuota": "quota" in quota["anchors"],
                                  "pickerOpened": focused(picker, "modelPicker")})
        w.ids.key("Escape")
        w.wait(lambda f: overlay_closed_at(f, "model-pill"), "Escape did not refocus the model pill")
        w.click("model-pill")
        w.wait(lambda f: focused(f, "modelPicker"), "reopened model search lost focus")
        w.ids.type_ascii("Second Model")
        w.wait(lambda f: "model-option-Second Model" in f["anchors"]
               and "model-option-Mock Model" not in f["anchors"], "model search did not filter its rows")
        w.ids.key("Return")
        w.wait(lambda f: overlay_closed_at(f, "draft", "textbox"),
               "choosing a model did not dismiss the picker and return focus to the draft")
        w.submit()
        w.state(sessionModel="second-model")



def update_notification(runner):
    manifest = Path(os.environ["PARITY_CONTRACT"]).with_name("release.json").read_bytes()

    class Feed(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path != "/latest.json":
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(manifest)))
            self.end_headers()
            self.wfile.write(manifest)

    with HTTPServer(("127.0.0.1", 0), Feed) as server:
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            feed = f"http://127.0.0.1:{server.server_port}/latest.json"
            with Window(runner, feed=feed) as w:
                w.ready()
                w.wait(lambda f: "releaseBadge" in f["anchors"], "release feed did not produce a badge")
                w.click("rail-notifications")
                opened = w.wait(lambda f: observed_button(f, "updateAction", "Update"),
                                "release feed did not produce an enabled Update action")
                w.capture("update-notification", {"badgeVisible": "releaseBadge" in opened["anchors"],
                                                  "oneUpdateAction": list(opened["anchors"]).count("updateAction") == 1})
                w.ids.key("Escape")
                w.wait(lambda f: overlay_closed_at(f, "rail-notifications"),
                       "closing Notifications did not restore focus to the bell")
        finally:
            server.shutdown()
            worker.join()

def tray(runner):
    require("--tray-helper" in runner.extra, "pass --tray-helper to exercise Linux tray activation")
    helper = Path(runner.extra[runner.extra.index("--tray-helper") + 1])
    registered = Path(tempfile.mkdtemp(prefix="tray-", dir=runner.private)) / "item.json"
    watcher = subprocess.Popen([str(helper), "--fixture-watcher", str(registered)],
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        require(watcher.stdout.readline().strip() == b"READY", "private tray watcher did not start")
        with Window(runner) as w:
            w.ready()
            w.submit(keyboard=True)
            w.settled()
            w.ids.key("l", "Control_L")
            w.wait(lambda frame: focused(frame, "draft"), "Compose did not focus the tray draft")
            w.ids.type_ascii(runner.content["draft"])
            before = w.state(draft=runner.content["draft"])
            eventually(registered.is_file, bool, "no private StatusNotifierItem registration")
            item = json.loads(registered.read_text(encoding="utf-8"))
            w.ids.request_close(w.window)
            hidden = eventually(lambda: not w.ids.mapped(w.window), bool, "close did not hide the real window")
            activated = subprocess.run(
                ["dbus-send", "--session", "--print-reply", "--reply-timeout=3000",
                 "--dest=" + item["destination"], item["path"], "org.kde.StatusNotifierItem.Activate",
                 "int32:0", "int32:0"], capture_output=True, text=True, timeout=5, check=False)
            require(activated.returncode == 0, f"StatusNotifierItem.Activate: {activated.stderr.strip()}")
            visible = eventually(lambda: w.ids.mapped(w.window), bool, "StatusNotifierItem activation did not map window")
            restored = w.state(draft=runner.content["draft"], session=before["state"]["session"])
            w.capture("tray-restored", {"trayRegistered": bool(item["destination"] and item["path"]),
                                        "closeHidWindow": hidden, "trayActivationRestored": visible,
                                        "draftPreserved": restored["state"]["draft"] == before["state"]["draft"]})
    finally:
        watcher.stdin.close()
        try:
            watcher.wait(timeout=3)
        except subprocess.TimeoutExpired:
            watcher.terminate()
            watcher.wait(timeout=3)


def native_plugins(runner):
    with Window(runner,native_plugins=True) as w:
        w.ready()
        w.click("stored:fixture-seed",from_edge=(18,20))
        w.settled()
        def views(f):
            return f["state"].get("nativePlugins",[])
        if runner.scene in (None,"plugin-block"):
            mounted=w.wait(lambda f:any(v["plugin"]=="parity-block" for v in views(f)) and "blockAction" in f["anchors"],"compiled directive did not mount")
            require(observed_button(mounted,"blockAction","Increment fixture"),"native plugin action not accessible")
            for _ in range(80):
                current=w.read()
                if current and current["anchors"].get("blockAction",{}).get("ax",{}).get("focused"):
                    break
                previous=w.observe.stat().st_mtime_ns
                w.ids.key("Tab")
                w.wait(lambda _f:w.observe.stat().st_mtime_ns!=previous,"Tab did not refresh the focus observation")
                time.sleep(0.06)
            else:
                raise Unavailable("Tab did not reach the native plugin button")
            w.ids.key("Return")
            active=w.wait(lambda f:any(v["plugin"]=="parity-block" and v["local"].get("activations")==1 for v in views(f)),"Enter did not activate directive")
            focused_action=bool(active["anchors"]["blockAction"]["ax"]["focused"])
            w.capture("plugin-block",{"pluginMounted":True,"buttonAccessible":True,"activatedByEnter":True,"focusStayed":focused_action})
        if runner.scene in (None,"plugin-page"):
            w.click("native-nav/contract-probe/page")
            opened=w.state(overlay="native-plugin")
            require("close" in opened["anchors"] and "pluginContent" in opened["anchors"],"native page missing content or Close")
            w.capture("plugin-page",{"pluginMounted":True,"closeClear":True})
            w.click("close")
            w.state(overlay=None)
        if runner.scene in (None,"plugin-workspace"):
            w.ids.key("k","Control_L")
            w.state(overlay="palette")
            w.ids.type_ascii("Probe: open workspace")
            w.ids.key("Return")
            w.wait(lambda f:"native-pane/contract-probe/workspace" in f["anchors"] and "pluginContent" in f["anchors"],"native workspace command did not mount its pane")
            w.capture("plugin-workspace",{"paletteCommandMounted":True})


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    def capture_argv(value):
        try:
            argv = json.loads(value)
        except ValueError as error:
            raise argparse.ArgumentTypeError("expected a JSON array of capture arguments") from error
        if not isinstance(argv, list) or not argv or not all(isinstance(arg, str) and arg for arg in argv):
            raise argparse.ArgumentTypeError("expected a nonempty JSON array of capture arguments")
        return argv
    parser.add_argument("--compositor-command", type=capture_argv,
                        help='argv of the isolated full-output capture tool, writing PNG to stdout')
    parser.add_argument("--portal-assets", type=Path, help="directory of prepared native assets from the reference build")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--intro-only", action="store_true", help="exercise just welcome and empty; the full contract stays incomplete")
    selection.add_argument("--scene", choices=(*DRAFT_SCENES,*PLUGIN_SCENES), help="run one draft or native plugin checkpoint")
    parser.add_argument("--exercise-intro-controls", action="store_true",
                        help="after intro captures, use XTest to exercise approval, effort and usage consent")
    parser.add_argument("binary", type=Path)
    parser.add_argument("extra", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    if args.exercise_intro_controls and not args.intro_only:
        parser.error("--exercise-intro-controls requires --intro-only")
    return args


def run_scenarios(runner):
    if runner.scene in PLUGIN_SCENES:
        runner.run(native_plugins)
        return {runner.scene}
    if runner.scene is not None:
        runner.run(draft_lifecycle)
        return {runner.scene}
    runner.run(streaming)
    if not runner.intro_only:
        runner.run(draft_lifecycle)
        runner.run(native_plugins)
        for page in ("capabilities", "connections", "library", "routines", "agents"):
            runner.run(overlay, page)
        runner.run(layouts)
        runner.run(layout_portrait)
        runner.run(layout_sidebar)
        runner.run(layout_workspaces)
        runner.run(resize)
        runner.run(theme, "dark")
        runner.run(theme, "light")
        runner.run(theme, "archie")
        runner.run(theme, "classic")
        runner.run(draft_restore)
        runner.run(boot_error)
        runner.run(reconnect)
        runner.run(fork_quota)
        runner.run(update_notification)
        runner.run(tray)
    return set(runner.contract["scenes"])


def main():
    args = parse_args()
    try:
        runner = Runner(args)
    except (Unavailable, OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 2
    try:
        expected = run_scenarios(runner)
    finally:
        runner.x11.close()
    for error in runner.errors:
        print(error, file=os.sys.stderr)
    missing = expected - runner.recorded
    if missing:
        print("Missing observations: " + ", ".join(sorted(missing)), file=os.sys.stderr)
    return 2 if missing or runner.errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
