#!/usr/bin/env python3
"""Real-pair acceptance: the release client driven with real input against the real gateway.

Started by ``run-real-pair`` inside a sealed namespace and a headless Gamescope display. It starts
``real_pair_backend.py`` (the gateway from this tree with fake models), launches the release client
with ``real_pair_bridge.py`` as its interpreter (fixture mode for the probe, real bridge underneath),
and walks Christopher's round 5 request with XTest mouse and keyboard. Each check is shown by the
client's probe state (``pair-*.json``) and a screenshot (``pair-*.png``); the gateway's own view is
read over a second, plain bridge connection, and what the fake models were sent is read from their
call logs. A failed step is recorded and the journey moves on; ``results.json`` has every check.
"""
import contextlib
import json
import os
import queue
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import traceback
import uuid
from pathlib import Path
from types import SimpleNamespace

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
import real_pair_agent_screen
import real_pair_always_send
import real_pair_boards
import real_pair_conclave
import real_pair_main_chat
import real_pair_fleet
import real_pair_user_bubble
from r5_acceptance import hover, open_menu, r5, rows_by_id as rows

VIEWPORTS = {"wide": [1280, 860], "narrow": [1024, 720], "broad": [1600, 1200]}
RESULTS = []
# The client's own sidebar request (workspace.rs ``refresh_list``).
LIST = {"scope": "stored", "picker": True, "chats_only": True, "limit": 80}


def capture(out, shot):
    assert os.environ.get("GAMESCOPE_WAYLAND_DISPLAY")
    assert Path(os.environ["XDG_RUNTIME_DIR"]).is_relative_to(out)
    shot.unlink(missing_ok=True)
    p = subprocess.run(["gamescopectl", "screenshot", str(shot), "4"], capture_output=True, timeout=3, check=False)
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        if shot.is_file():
            data = shot.read_bytes()
            if data.endswith(b"IEND\xaeB`\x82"):
                sys.stdout.buffer.write(data)
                return
        time.sleep(0.05)
    raise RuntimeError(f"Gamescope did not finish capture (exit {p.returncode})")


# ── the backend and a plain connection to it ────────────────────────────────────────────────


class Backend:
    def __init__(self, out):
        self.out = out
        self.home = Path(os.environ["HERMES_HOME"])
        self.proc = None

    def start(self):
        env = {**os.environ, "PYTHONPATH": os.environ["REAL_PAIR_TREE"]}
        self.log = open(self.out / "backend.log", "ab")
        self.proc = subprocess.Popen([os.environ["REAL_PAIR_PYTHON"], "-B", str(SCRIPTS / "real_pair_backend.py"),
                                      str(self.out)], cwd=os.environ["REAL_PAIR_TREE"], env=env,
                                     stdin=subprocess.DEVNULL, stdout=self.log, stderr=subprocess.STDOUT,
                                     start_new_session=True)
        deadline = time.monotonic() + 90
        while not (self.home / "gateway.sock").exists():
            if self.proc.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError("the gateway did not start; see backend.log")
            time.sleep(0.2)
        while True:  # the socket answers "starting" until the gateway finished booting
            try:
                Gateway().close()
                return
            except RuntimeError:
                if self.proc.poll() is not None or time.monotonic() > deadline:
                    raise
                time.sleep(1)

    def stop(self):
        if self.proc and self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            try:
                self.proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
                self.proc.wait(timeout=10)

    def signal(self, number):
        os.killpg(self.proc.pid, number)

    def kill(self):
        """What a crash or the OOM killer does: no shutdown code runs."""
        self.signal(signal.SIGKILL)
        self.proc.wait(timeout=20)

    def calls(self, name):
        try:
            return [json.loads(line) for line in (self.out / name).read_text().splitlines() if line.strip()]
        except OSError:
            return []

    def helper_calls(self, kind=None):
        return [c for c in self.calls("helper-calls.jsonl") if kind is None or c["kind"] == kind]

    def model_calls(self, kind="chat"):
        return [c for c in self.calls("model-calls.jsonl") if c["kind"] == kind]

    def chat_to(self, typed):
        """The last chat request whose user message carries *typed* (what the agent received; the
        backend may add a project block before it and a system note after it)."""
        return next((c for c in reversed(self.model_calls()) if typed in c["last_user"]), None)

    def set_control(self, name, value):
        path = self.out / name
        if value is None:
            path.unlink(missing_ok=True)
        else:
            path.write_text(json.dumps(value))

    def config(self):
        return (self.home / "config.yaml").read_text()


class Gateway:
    """Another client on the same gateway through the same bridge (no GUI): the gateway's own view."""

    def __init__(self):
        fake = b"pass\n"
        self.proc = subprocess.Popen(
            [str(SCRIPTS / "real_pair_bridge.py"), "-I", "-B", "-u", "-c",
             f"import sys;exec(compile(sys.stdin.buffer.read({len(fake)}).decode(),'<gateway>','exec'))", "--configured"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env={k: v for k, v in os.environ.items() if k != "REAL_PAIR_WIRE_DIR"})
        stdin, stdout = self.proc.stdin, self.proc.stdout
        assert stdin is not None and stdout is not None  # both are PIPEs above
        self.stdin, self.stdout = stdin, stdout
        self.stdin.write(fake)
        self.stdin.flush()
        self.frames = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.next = 0
        first = self.frames.get(timeout=30)
        if first.get("bridge") != "connected":
            self.close()
            raise RuntimeError(f"probe bridge did not connect: {first}")

    def _read(self):
        for line in self.stdout:
            self.frames.put(json.loads(line))

    def call(self, method, **params):
        self.next += 1
        ident = self.next
        self.stdin.write((json.dumps({"jsonrpc": "2.0", "id": ident, "method": method, "params": params}) + "\n").encode())
        self.stdin.flush()
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            frame = self.frames.get(timeout=30)
            if frame.get("id") == ident:
                if "error" in frame:
                    raise RuntimeError(f"{method}: {frame['error']}")
                return frame["result"]
        raise RuntimeError(f"{method}: no reply")

    def rows(self, **params):
        page = self.call("session.list", **{**LIST, **params})
        return {row["session_id"]: row for row in page.get("sessions", [])}

    def close(self):
        try:
            self.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()


def gw(method, **params):
    probe = Gateway()
    try:
        return probe.call(method, **params)
    finally:
        probe.close()


def gateway_rows(**params):
    page = gw("session.list", **{**LIST, **params})
    return {row["session_id"]: row for row in page.get("sessions", [])}


def gateway_until(accept, seconds=15, **params):
    """Gateway rows once *accept(rows)* holds (else the last rows read)."""
    deadline = time.monotonic() + seconds
    while True:
        found = gateway_rows(**params)
        if accept(found) or time.monotonic() > deadline:
            return found
        time.sleep(0.7)


def projects():
    return gw("projects.list")["projects"]


def gateway_info(sid):
    probe = Gateway()
    try:
        snap = probe.call("session.resume", session_id=sid, display_projection=False)
        return snap.get("info") or {}
    finally:
        probe.close()


# ── checks and the client ───────────────────────────────────────────────────────────────────


class Check:
    def __init__(self, step):
        self.step = step

    def __call__(self, behaviour, ok, detail=""):
        RESULTS.append({"step": self.step, "behaviour": behaviour, "ok": bool(ok), "detail": str(detail)[:900]})
        print(("PASS " if ok else "FAIL ") + f"[{self.step}] {behaviour}" + ("" if ok else f" :: {str(detail)[:500]}"),
              flush=True)
        return ok


def wait(window, accept, reason, seconds=20):
    from parity_driver import eventually
    return eventually(window.read, accept, reason, seconds)


def soft_wait(window, accept, seconds=20):
    """The frame once ``accept`` holds, else None: it timed out, or a frame lacked the shape it reads."""
    from parity_driver import Unavailable
    try:
        return wait(window, accept, "", seconds)
    except (Unavailable, LookupError, TypeError):
        return None


def row_of(window, sid):
    return rows(window).get(sid)


def shot(window, out, name, settle=0.35, park=True):
    if park:
        window.ids.move(0, 0)
    time.sleep(settle)
    window.png(out / f"pair-{name}.png")
    (out / f"pair-{name}.json").write_text(json.dumps(window.read(), indent=1), encoding="utf-8")


def new_chat(window):
    """Back to one empty tile (``shell_acceptance.reset_journey_chat``, retrying a dropped key)."""
    window.ready()
    for _ in range(4):
        while window.read()["state"]["tabs"] > 1:
            count = window.read()["state"]["tabs"]
            window.ids.key("w", "Control_L", "Alt_L")
            soft_wait(window, lambda f: f["state"]["tabs"] == count - 1, 3)
        window.ids.key("w", "Control_L", "Alt_L")
        if soft_wait(window, lambda f: f["state"]["session"] is None and f["state"]["draft"] == ""
                     and f["state"]["fullscreen"] is None and f["state"]["tabs"] == 1, 3):
            return
    window.state(session=None, draft="", fullscreen=None)


def open_project_editor(w, pid, name):
    open_settings(w)
    if w.read()["state"]["pantheon"]["editingProject"] != pid:
        scroll_to(w, f"project-{name}", "appearance-dark")
        w.click(f"project-{name}")
    w.wait(lambda f: f["state"]["pantheon"]["editingProject"] == pid, "the project editor did not open")


def type_into_draft(window, text):
    window.wait(lambda f: f["state"]["overlay"] is None, "an overlay covers the composer")
    window.click("draft")
    window.wait(lambda f: f["state"]["draftFocused"], "composer did not take focus")
    window.ids.key("a", "Control_L")
    window.ids.key("BackSpace")
    window.ids.type_ascii(text)
    window.state(draft=text)


def press_send(window, text):
    """Return in the composer; pressed again if the key was dropped (the draft is still there)."""
    for _ in range(3):
        window.ids.key("Return")
        if soft_wait(window, lambda f: f["state"]["draft"] != text, 3):
            return
    raise AssertionError(f"Return never sent the draft: {text}")


def send(window, text, reply=True, seconds=40):
    """Type *text* into the active composer and send it; wait for its reply to finish. Returns the sid."""
    type_into_draft(window, text)
    before = len(window.read()["state"]["messages"])
    press_send(window, text)
    wait(window, lambda f: ["user", text] in f["state"]["messages"][max(0, before - 1):],
         f"the sent message did not show as typed: {text}", seconds)
    if reply:
        wait(window, lambda f: not f["state"]["running"] and f["state"]["messages"]
             and f["state"]["messages"][-1][0] == "assistant" and len(f["state"]["messages"]) >= before + 2
             and f["state"]["session"], f"no finished reply to: {text}", seconds)
    return window.read()["state"]["session"]


def open_settings(window):
    window.click("sidebar-settings")
    window.state(overlay="appearance")


def close_overlay(window):
    if window.read()["state"]["overlay"]:
        window.ids.key("Escape")
    window.ready()


def scroll_to(window, name, over):
    from r5_acceptance import scroll_to as r5_scroll
    r5_scroll(window, name, over)


def open_chat(window, sid):
    window.click(f"stored:{sid}")
    return wait(window, lambda f: f["state"]["session"] == sid and not f["state"]["running"], f"{sid} did not open")


STEPS = {}


def step(function):
    STEPS[function.__name__] = function
    return function


class Journey:
    def __init__(self, runner, backend, out):
        self.runner, self.backend, self.out = runner, backend, out
        self.window = None
        self.chats = {}

    def launch(self, name="client-a"):
        from parity_driver import Window as Base

        class PairWindow(Base):
            def png(self, path):
                from frame_capture import check_pixels, png_format
                _, client = self.ids.client_geometry(self.window)
                assert tuple(client[2:]) == tuple(self.viewport)
                data = subprocess.check_output(self.runner.compositor, timeout=10)
                size, depth, mode = png_format(data)
                assert size == tuple(self.viewport) and depth == 8 and mode in (2, 6), (size, self.viewport)
                path.write_bytes(data)
                rgba = subprocess.check_output(["magick", str(path), "-depth", "8", "RGBA:-"], timeout=10)
                check_pixels(rgba, size)
                return data

        private = self.runner.private / name
        private.mkdir(parents=True, exist_ok=True, mode=0o700)
        os.environ["REAL_PAIR_WIRE_DIR"] = str(private)  # what this client sends: private/<name>/wire-*.jsonl
        try:
            window = PairWindow(self.runner, private=private)
        finally:
            os.environ.pop("REAL_PAIR_WIRE_DIR", None)
        window.ready()
        window.wait(lambda f: f["state"]["pantheon"]["supported"], "the client did not see pantheon-r5-v1")
        return window

    def restart(self):
        assert self.window is not None, "restart() follows launch()"
        self.window.stop()
        self.window = self.launch()
        return self.window


# ── steps ───────────────────────────────────────────────────────────────────────────────────


@step
def stream_and_auto(j, check):
    """A new Auto chat: streamed reply, routed on the first prompt only, a manual pick sticks."""
    w, b = j.window, j.backend
    new_chat(w)
    frame = w.read()
    check("new chat pill reads Auto before the first prompt", not frame["state"]["modelPillLabel"]["routed"]
          and frame["state"]["modelPillLabel"]["manual"] is None
          and any(k.startswith("auto-mark-") or k.startswith("enhance-mark-") or k == "model-pill" for k in frame["anchors"]),
          frame["state"]["modelPillLabel"])
    shot(w, j.out, "auto-before")
    routes = len(b.helper_calls("route"))
    text = "What is the capital of Australia, take your time"
    type_into_draft(w, text)
    press_send(w, text)
    streamed = soft_wait(w, lambda f: f["state"]["running"] and (f["state"].get("stream") or ""), 30)
    check("reply streams in while the turn runs", streamed is not None,
          json.dumps(streamed["state"].get("stream"))[:200] if streamed else None)
    frame = wait(w, lambda f: not f["state"]["running"] and f["state"]["messages"]
                 and f["state"]["messages"][-1][0] == "assistant", "the turn did not finish", 40)
    sid = frame["state"]["session"]
    j.chats["auto"] = sid
    last = frame["state"]["messages"][-1][1]
    check("streamed reply is the fake model's full text", "Fake model" in last and "Australia" in last, last)
    check("first prompt was routed by the helper", len(b.helper_calls("route")) == routes + 1,
          b.helper_calls("route")[-1:])
    frame = soft_wait(w, lambda f: (f["state"]["modelPillLabel"]["model"] or "").startswith("claude-sonnet-5-5"), 10) or w.read()
    label = frame["state"]["modelPillLabel"]
    check("pill shows the routed model, not Auto", label["routed"] and (label["model"] or "").startswith("claude-sonnet-5-5"),
          label)
    check("route reason reaches the client", label["reason"] == "Quick factual question", label)
    chat = b.chat_to(text)
    check("the turn ran on the routed model", chat and (chat["model"] or "").startswith("claude-sonnet-5-5"),
          chat and chat["model"])
    shot(w, j.out, "auto-routed")
    hover(w, "model-pill", settle=1.2)
    shot(w, j.out, "auto-tooltip", settle=0.1, park=False)
    # A second prompt never re-routes, even one the router would call hard.
    second = "Now plan the architecture for a sync engine across the whole app"
    send(w, second)
    chat = b.chat_to(second)
    frame = w.read()
    check("second prompt keeps the routed model", chat and (chat["model"] or "").startswith("claude-sonnet-5-5")
          and frame["state"]["modelPillLabel"]["routed"], [chat and chat["model"], frame["state"]["modelPillLabel"]])
    info = gateway_info(sid)
    check("gateway still says routed quick after the second prompt",
          info.get("route_tier") == "quick" and info.get("auto_routed") is True,
          {k: info.get(k) for k in ("auto_routed", "route_tier", "route_reason", "model", "provider")})
    # A manual pick sticks.
    w.click("model-pill")
    w.state(overlay="model-picker")
    time.sleep(0.4)
    options = sorted(k for k in w.read()["anchors"] if k.startswith("model-option-"))
    (j.out / "pair-model-options.json").write_text(json.dumps(options, indent=1))
    pick = next((k for k in options if "Opus" in k and "Max" in k), None) or next((k for k in options if "Opus" in k), None)
    check("model picker lists the real catalog", bool(pick), options)
    if pick:
        w.click(pick)
        wait(w, lambda f: f["state"]["modelPillLabel"]["manual"] is not None
             or not f["state"]["modelPillLabel"]["routed"], "manual pick did not land")
        close_overlay(w)
        third = "Thanks, now list three risks"
        send(w, third)
        chat = b.chat_to(third)
        frame = w.read()
        check("manual pick runs the next turn on the picked model",
              chat and (chat["model"] or "").startswith("claude-opus-5-5"), chat and chat["model"])
        check("pill drops the Auto mark after a manual pick", not frame["state"]["modelPillLabel"]["routed"]
              and not any(k.startswith("auto-mark-") for k in frame["anchors"]), frame["state"]["modelPillLabel"])
        info = gateway_info(sid)
        check("gateway agrees the chat is no longer Auto", info.get("auto_routed") is False,
              {k: info.get(k) for k in ("auto_routed", "route_tier", "model")})
        shot(w, j.out, "manual-pick")


@step
def projects_auto(j, check):
    """A first prompt naming a qualifying project creates it once; labels everywhere; reused."""
    w, b = j.window, j.backend
    new_chat(w)
    before = [p for p in projects() if p["name"].casefold() == "gimme"]
    check("no Gimme project before the prompt", not before, before)
    text = "Add streak badges to the Gimme app"
    sid = send(w, text)
    j.chats["gimme"] = sid
    found = [p for p in projects() if p["name"].casefold() == "gimme"]
    check("the first prompt created the Gimme project once", len(found) == 1 and found[0]["auto_created"], found)
    gimme = found[0] if found else {"id": None, "color": None}
    j.chats["gimme_project"] = gimme["id"]
    frame = soft_wait(w, lambda f: any(r["id"] == sid and r["project"] == "Gimme" and r["title"]
                                       for r in f["state"]["pantheon"]["rows"]), 15) or w.read()
    row = next((r for r in frame["state"]["pantheon"]["rows"] if r["id"] == sid), None)
    check("the row shows the Gimme project", row and row["project"] == "Gimme", row)
    frame = soft_wait(w, lambda f: any(r["id"] == sid and r["title"] and r["title"] != "New chat"
                                       for r in f["state"]["pantheon"]["rows"]), 15) or w.read()
    row = next((r for r in frame["state"]["pantheon"]["rows"] if r["id"] == sid), None)
    stored = gateway_rows().get(sid, {})
    check("the title does not repeat the project name", row and row["title"] and "gimme" not in row["title"].casefold()
          and "gimme" not in (stored.get("title") or "").casefold(), [row, stored.get("title")])
    tile = next((t for t in frame["state"]["pantheon"]["tiles"] if t["sid"] == sid), None)
    check("the tile header shows {Project} / {Title}", tile and tile["project"] == "Gimme"
          and tile["title"] and "gimme" not in tile["title"].casefold(), tile)
    check("the row's color is the project's", stored.get("project", {}).get("color") == gimme["color"]
          and gimme["color"], [stored.get("project"), gimme])
    first_chat = b.chat_to(text)
    check("the agent got the project block with the first prompt",
          first_chat and first_chat["last_user"].startswith("<project>") and "Gimme" in first_chat["last_user"],
          first_chat and first_chat["last_user"][:300])
    # Two tiles so the tile header is painted: the Gimme chat beside an empty one.
    w.ids.key("Return", "Control_L", "Alt_L")
    w.state(tabs=2)
    shot(w, j.out, "project-row-and-header")
    new_chat(w)
    open_settings(w)
    found_frame = soft_wait(w, lambda f: any(p["name"] == "Gimme" and p["auto"] for p in f["state"]["pantheon"]["projects"]), 10)
    check("Settings lists the auto-created project", found_frame is not None, r5(w)["projects"])
    try:
        scroll_to(w, "project-Gimme", "appearance-dark")
    except AssertionError:
        pass
    shot(w, j.out, "settings-lists-gimme")
    close_overlay(w)
    # A second chat for the same project reuses it.
    new_chat(w)
    text2 = "Make the Gimme streak badge animation shorter"
    sid2 = send(w, text2)
    j.chats["gimme2"] = sid2
    frame = soft_wait(w, lambda f: any(r["id"] == sid2 and r["project"] == "Gimme"
                                       for r in f["state"]["pantheon"]["rows"]), 15) or w.read()
    after = [p for p in projects() if p["name"].casefold() == "gimme"]
    stored = gateway_rows().get(sid2, {})
    check("a second Gimme chat reuses the project", len(after) == 1 and (stored.get("project") or {}).get("id") == gimme["id"],
          [after, stored.get("project")])
    check("the second chat's row shows Gimme", any(r["id"] == sid2 and r["project"] == "Gimme"
                                                   for r in frame["state"]["pantheon"]["rows"]), row_of(w, sid2))
    shot(w, j.out, "project-reused")


def find_project(name):
    return next((p for p in projects() if p["name"] == name), None)


def edit_project_field(w, anchor, text, append=False):
    scroll_to(w, anchor, "project-name")
    w.click(anchor)
    if append:
        w.ids.key("End", "Control_L")
    else:
        w.ids.key("a", "Control_L")
    w.ids.type_ascii(text)


@step
def projects_settings(j, check):
    """Settings: create, rename, recolor, instructions, delete; what the model receives each time."""
    w, b = j.window, j.backend
    new_chat(w)
    open_settings(w)
    scroll_to(w, "project-new", "appearance-dark")
    w.click("project-new")
    w.wait(lambda f: (f["state"]["pantheon"]["editingProject"] or "") != "", "new project editor did not open")
    w.ids.key("a", "Control_L")
    w.ids.type_ascii("Finances")
    w.ids.key("Return")
    w.wait(lambda f: any(p["name"] == "Finances" and not p["id"].startswith("new-")
                         for p in f["state"]["pantheon"]["projects"]), "the new project was not saved")
    created = find_project("Finances")
    check("create: the gateway has the project", created is not None and not created["auto_created"], created)
    pid = created and created["id"]
    edit_project_field(w, "project-name", "Household finances")
    w.ids.key("Return")
    renamed = None
    for _ in range(20):
        renamed = find_project("Household finances")
        if renamed:
            break
        time.sleep(0.3)
    check("rename: the gateway has the new name", renamed and renamed["id"] == pid, renamed)
    palette = gw("projects.palette")["colors"]
    color = next(c for c in palette if c != (renamed or created or {}).get("color"))
    scroll_to(w, f"project-color-{color}", "project-name")
    w.click(f"project-color-{color}")
    recolored = None
    for _ in range(20):
        recolored = find_project("Household finances")
        if recolored and recolored["color"] == color:
            break
        time.sleep(0.3)
    check("recolor: the gateway has the new color", recolored and recolored["color"] == color, [color, recolored])
    edit_project_field(w, "project-instructions", "Always answer in euros.")
    saved = None
    for _ in range(20):
        saved = find_project("Household finances")
        if saved and saved["instructions"] == "Always answer in euros.":
            break
        time.sleep(0.3)
    check("instructions: the gateway has them", saved and saved["instructions"] == "Always answer in euros.", saved)
    shot(w, j.out, "settings-project-edited")
    close_overlay(w)
    # A chat in the project gets the instructions, once, then again after an edit.
    new_chat(w)
    sid = send(w, "Plan my monthly budget")
    j.chats["finance"] = sid
    open_menu(w, sid)
    w.click("menu-project")
    w.wait(lambda f: f["state"]["pantheon"]["menu"]["page"] == "Projects", "project page did not open")
    w.click(f"menu-project-{pid}")
    wait(w, lambda f: any(r["id"] == sid and r["project"] == "Household finances" for r in f["state"]["pantheon"]["rows"]),
         "the chosen project did not show")
    stored = gateway_until(lambda r: (r.get(sid, {}).get("project") or {}).get("id") == pid)
    check("change project from the menu reaches the gateway", (stored.get(sid, {}).get("project") or {}).get("id") == pid,
          stored.get(sid))
    send(w, "List three savings ideas")
    chat = b.chat_to("List three savings ideas")
    check("the model receives the project instructions", chat and "<project>" in chat["last_user"]
          and "Always answer in euros." in chat["last_user"], chat and chat["last_user"][:400])
    send(w, "And one more idea")
    chat = b.chat_to("And one more idea")
    check("unchanged instructions are not repeated on the next turn", chat and "<project>" not in chat["last_user"],
          chat and chat["last_user"][:300])
    open_project_editor(w, pid, "Household finances")
    edit_project_field(w, "project-instructions", " Round to whole euros.", append=True)
    edited = None
    for _ in range(20):
        edited = find_project("Household finances")
        if edited and edited["instructions"].endswith("Round to whole euros."):
            break
        time.sleep(0.3)
    check("edit instructions: the gateway has the edit", edited and edited["instructions"]
          == "Always answer in euros. Round to whole euros.", edited)
    close_overlay(w)
    send(w, "Another savings idea")
    chat = b.chat_to("Another savings idea")
    check("the model receives the edited instructions", chat and "<project>" in chat["last_user"]
          and "Round to whole euros." in chat["last_user"], chat and chat["last_user"][:400])
    # Delete: asks first, the chat loses its label, the model stops getting the block.
    open_project_editor(w, pid, "Household finances")
    scroll_to(w, "project-delete", "project-instructions")
    w.click("project-delete")
    w.wait(lambda f: f["state"]["pantheon"]["confirmDelete"], "delete did not ask first")
    scroll_to(w, "project-delete-confirm", "project-delete")
    shot(w, j.out, "settings-project-delete-confirm", settle=0.1)
    w.click("project-delete-confirm")
    w.wait(lambda f: all(p["id"] != pid for p in f["state"]["pantheon"]["projects"]), "the project was not deleted")
    check("delete: the gateway no longer lists it", find_project("Household finances") is None, projects())
    close_overlay(w)
    frame = soft_wait(w, lambda f: any(r["id"] == sid and r["project"] is None for r in f["state"]["pantheon"]["rows"]), 10)
    check("delete: the chat drops its label", frame is not None, row_of(w, sid))
    send(w, "One last savings idea")
    chat = b.chat_to("One last savings idea")
    check("after delete the model gets no project block", chat and "<project>" not in chat["last_user"],
          chat and chat["last_user"][:300])
    shot(w, j.out, "project-deleted")


def make_chat(w, text):
    new_chat(w)
    return send(w, text)


def menu_rename(w, sid, name):
    open_menu(w, sid)
    w.click("menu-rename")
    w.wait(lambda f: f["state"]["pantheon"]["renaming"] == sid, "inline rename did not start")
    w.ids.key("a", "Control_L")
    w.ids.type_ascii(name)
    w.ids.key("Return")
    wait(w, lambda f: f["state"]["pantheon"]["renaming"] is None, "rename field stayed open")


@step
def row_menu(j, check):
    """Rename, change project, pin, archive, delete with and without undo: on an open and a closed chat."""
    w = j.window
    gimme = j.chats.get("gimme_project") or (find_project("Gimme") or {}).get("id")
    chats = {}
    for case in ("open", "closed", "undo-open", "undo-closed", "gone-open", "gone-closed"):
        chats[case] = make_chat(w, f"Menu case {case.replace('-', ' ')}")
    new_chat(w)
    shot(w, j.out, "menu-start")
    for case in ("open", "closed"):
        sid = chats[case]
        if case == "open":
            open_chat(w, sid)
        tabs = w.read()["state"]["tabs"]
        name = f"Renamed {case} chat"
        menu_rename(w, sid, name)
        stored = gateway_until(lambda r: r.get(sid, {}).get("title") == name)
        check(f"{case}: rename reaches the gateway", stored.get(sid, {}).get("title") == name,
              [stored.get(sid, {}).get("title"), r5(w)["notes"]])
        if gimme:
            open_menu(w, sid)
            w.click("menu-project")
            w.wait(lambda f: f["state"]["pantheon"]["menu"]["page"] == "Projects", "project page did not open")
            w.click(f"menu-project-{gimme}")
            stored = gateway_until(lambda r: (r.get(sid, {}).get("project") or {}).get("id") == gimme)
            check(f"{case}: change project reaches the gateway", (stored.get(sid, {}).get("project") or {}).get("id") == gimme,
                  [stored.get(sid, {}).get("project"), r5(w)["notes"]])
        open_menu(w, sid)
        w.click("menu-pin")
        stored = gateway_until(lambda r: r.get(sid, {}).get("pinned") is True)
        check(f"{case}: pin reaches the gateway", stored.get(sid, {}).get("pinned") is True,
              [{k: stored.get(sid, {}).get(k) for k in ("pinned", "title")}, r5(w)["notes"]])
        shot(w, j.out, f"menu-{case}-pinned")
        open_menu(w, sid)
        w.click("menu-pin")
        stored = gateway_until(lambda r: not r.get(sid, {}).get("pinned"))
        check(f"{case}: unpin reaches the gateway", not stored.get(sid, {}).get("pinned"), stored.get(sid))
        check(f"{case}: no refusal notes", sid not in r5(w)["notes"], r5(w)["notes"])
        frame = w.read()
        check(f"{case}: the menu did not open or close a tile", frame["state"]["tabs"] == tabs
              and (frame["state"]["session"] == sid) == (case == "open"), [frame["state"]["tabs"], frame["state"]["session"]])
        open_menu(w, sid)
        w.click("menu-archive")
        stored = gateway_until(lambda r: sid not in r)
        archived = gateway_rows(archived="only")
        check(f"{case}: archive reaches the gateway", sid not in stored and sid in archived,
              [sid in stored, sid in archived, r5(w)["notes"]])
        new_chat(w)
    for case in ("undo-open", "undo-closed"):
        sid = chats[case]
        if case == "undo-open":
            open_chat(w, sid)
        open_menu(w, sid)
        w.click("menu-delete")
        w.wait(lambda f: f["state"]["pantheon"]["deleting"] == sid, "delete did not start")
        shot(w, j.out, f"menu-{case}-deleting", settle=0.1)
        w.click("undo-delete")
        wait(w, lambda f: f["state"]["pantheon"]["deleting"] is None and sid in
             {r["id"] for r in f["state"]["pantheon"]["rows"]}, "Undo did not restore the chat")
        time.sleep(7)
        check(f"{case}: delete then undo keeps the chat on the gateway", sid in gateway_rows() and sid in rows(w),
              r5(w)["notes"])
        new_chat(w)
    for case in ("gone-open", "gone-closed"):
        sid = chats[case]
        if case == "gone-open":
            open_chat(w, sid)
        open_menu(w, sid)
        w.click("menu-delete")
        w.wait(lambda f: f["state"]["pantheon"]["deleting"] == sid, "delete did not start")
        time.sleep(6.8)
        stored = gateway_until(lambda r: sid not in r)
        check(f"{case}: delete without undo removes it from the gateway", sid not in stored, r5(w)["notes"])
        frame = soft_wait(w, lambda f: sid not in {r["id"] for r in f["state"]["pantheon"]["rows"]}
                          and f["state"]["pantheon"]["deleting"] is None, 10)
        check(f"{case}: and from the list, with no refusal", frame is not None and sid not in r5(w)["notes"],
              r5(w)["notes"])
        new_chat(w)
    shot(w, j.out, "menu-done")


def enhanced_marks(frame):
    return sorted(k for k in frame["anchors"] if k.startswith("message-enhanced/"))


@step
def enhancement(j, check):
    """Enhancement on: rewrite shown as typed with Enhanced; pass-through; helper timeout. Off: no call."""
    w, b = j.window, j.backend
    new_chat(w)
    if not r5(w)["enhance"]:
        w.click("model-pill")
        w.state(overlay="model-picker")
        w.click("enhance-prompts")
        wait(w, lambda f: f["state"]["pantheon"]["enhance"], "enhancement did not switch on")
        close_overlay(w)
    typed = "fix the login crash on the profile screen"
    sent = "Fix the login crash on the profile screen, and add a test that proves it stays fixed"
    sid = send(w, typed)
    j.chats["enhanced"] = sid
    frame = soft_wait(w, lambda f: enhanced_marks(f), 10) or w.read()
    users = [t for r, t in frame["state"]["messages"] if r == "user"]
    check("rewritten prompt: the bubble shows what was typed", users and users[-1] == typed, users[-1:])
    check("rewritten prompt: Enhanced is offered", len(enhanced_marks(frame)) == 1, enhanced_marks(frame))
    chat = b.chat_to(sent)
    check("rewritten prompt: the model got the rewrite", chat is not None, b.model_calls()[-1]["last_user"][:300])
    if enhanced_marks(frame):
        w.click(enhanced_marks(frame)[0])
        opened = soft_wait(w, lambda f: any(k.startswith("enhanced-text/") for k in f["anchors"]), 5)
        check("Enhanced reveals the sent text", opened is not None)
        shot(w, j.out, "enhanced-live")
    new_chat(w)
    frame = open_chat(w, sid)
    frame = soft_wait(w, lambda f: enhanced_marks(f), 10) or w.read()
    users = [t for r, t in frame["state"]["messages"] if r == "user"]
    check("after reopening: bubble as typed, Enhanced still offered", users and users[0] == typed
          and len(enhanced_marks(frame)) == 1, [users, enhanced_marks(frame)])
    if enhanced_marks(frame):
        w.click(enhanced_marks(frame)[0])
        soft_wait(w, lambda f: any(k.startswith("enhanced-text/") for k in f["anchors"]), 5)
        shot(w, j.out, "enhanced-reopened")
    calls = len(b.helper_calls("enhance"))
    passthrough = "Explain how the profile screen loads its data"
    send(w, passthrough)
    frame = w.read()
    check("pass-through: the helper was asked", len(b.helper_calls("enhance")) == calls + 1, b.helper_calls("enhance")[-1:])
    check("pass-through: no Enhanced, model got it as typed", len(enhanced_marks(frame)) == 1
          and b.chat_to(passthrough) is not None, [enhanced_marks(frame), b.model_calls()[-1]["last_user"][:200]])
    slow = "fix the slow helper case in the settings page"
    began = time.monotonic()
    send(w, slow, seconds=60)
    took = time.monotonic() - began
    frame = w.read()
    timed = [c for c in b.helper_calls("enhance") if c["message"] == slow]
    check("helper timeout: the helper was asked", bool(timed), b.helper_calls("enhance")[-1:])
    check("helper timeout: prompt sent as typed and the turn ran", b.chat_to(slow) is not None
          and len(enhanced_marks(frame)) == 1 and frame["state"]["messages"][-1][0] == "assistant",
          [b.model_calls()[-1]["last_user"][:200], enhanced_marks(frame)])
    check("helper timeout: the wait stayed near the 4 s deadline", took < 14, f"{took:.1f}s")
    shot(w, j.out, "enhance-timeout")
    # Off: the helper is not called for enhancement.
    w.click("model-pill")
    w.state(overlay="model-picker")
    w.click("enhance-prompts")
    wait(w, lambda f: not f["state"]["pantheon"]["enhance"], "enhancement did not switch off")
    shot(w, j.out, "enhance-off", settle=0.2)
    close_overlay(w)
    calls = len(b.helper_calls("enhance"))
    off = "fix the toggle so it remembers its state"
    send(w, off)
    check("enhancement off: the helper is not called", len(b.helper_calls("enhance")) == calls,
          b.helper_calls("enhance")[-1:])
    check("enhancement off: the model gets the prompt as typed", b.chat_to(off) is not None,
          b.model_calls()[-1]["last_user"][:200])
    w.click("model-pill")
    w.state(overlay="model-picker")
    w.click("enhance-prompts")
    wait(w, lambda f: f["state"]["pantheon"]["enhance"], "enhancement did not switch back on")
    close_overlay(w)


def finish_hidden(w, j, text, park_on):
    """Start a slow turn, then close its tile and look at another chat, so it finishes out of sight.
    (Clicking another row while a turn runs opens it in a second tile and keeps this one on screen.)"""
    new_chat(w)
    type_into_draft(w, text)
    press_send(w, text)
    frame = wait(w, lambda f: f["state"]["running"] and f["state"]["session"], "the slow turn did not start", 30)
    sid = frame["state"]["session"]
    new_chat(w)
    open_chat(w, park_on)
    frame = w.read()
    assert all(t["sid"] != sid for t in frame["state"]["pantheon"]["tiles"]), "the slow chat is still in a tile"
    return sid


@step
def read_state(j, check):
    """Unread when a turn finishes out of sight; read on open; survives restart; same on a second client."""
    w = j.window
    park = j.chats.get("auto") or make_chat(w, "A chat to park on")
    sid = finish_hidden(w, j, "take your time and draft the release notes", park)
    j.chats["unread"] = sid
    stored = gateway_until(lambda r: sid in r and not r[sid]["running"] and r[sid]["message_count"] >= 2, 40)
    check("the out-of-sight turn finished (gateway row idle, reply stored)", sid in stored
          and not stored[sid]["running"] and stored[sid]["message_count"] >= 2, stored.get(sid))
    frame = soft_wait(w, lambda f: any(r["id"] == sid and r["unread"] and not r["running"]
                                       for r in f["state"]["pantheon"]["rows"]), 15)
    check("a chat that finishes out of sight shows as unread", frame is not None, row_of(w, sid))
    check("the gateway agrees it is unread", stored.get(sid, {}).get("unread") is True, stored.get(sid))
    shot(w, j.out, "read-unread")
    open_chat(w, sid)
    frame = soft_wait(w, lambda f: any(r["id"] == sid and not r["unread"] for r in f["state"]["pantheon"]["rows"]), 10)
    check("opening it turns it read", frame is not None, row_of(w, sid))
    stored = gateway_until(lambda r: r.get(sid, {}).get("unread") is False, 10)
    check("the gateway has it read", stored.get(sid, {}).get("unread") is False, stored.get(sid))
    shot(w, j.out, "read-opened")
    # A second unread chat, then a restart and a second client.
    other = finish_hidden(w, j, "take your time and outline the migration", park)
    j.chats["unread2"] = other
    gateway_until(lambda r: other in r and not r[other]["running"] and r[other]["message_count"] >= 2, 40)
    soft_wait(w, lambda f: any(r["id"] == other and r["unread"] and not r["running"]
                               for r in f["state"]["pantheon"]["rows"]), 15)
    new_chat(w)
    w = j.restart()
    frame = soft_wait(w, lambda f: {sid, other} <= {r["id"] for r in f["state"]["pantheon"]["rows"]}, 15) or w.read()
    seen = {r["id"]: r["unread"] for r in frame["state"]["pantheon"]["rows"] if r["id"] in (sid, other)}
    check("after a client restart: read stays read, unread stays unread", seen == {sid: False, other: True}, seen)
    shot(w, j.out, "read-after-restart")
    second = j.launch("client-b")
    try:
        frame = soft_wait(second, lambda f: {sid, other} <= {r["id"] for r in f["state"]["pantheon"]["rows"]}, 15) or second.read()
        seen = {r["id"]: r["unread"] for r in frame["state"]["pantheon"]["rows"] if r["id"] in (sid, other)}
        check("a second client sees the same read state", seen == {sid: False, other: True}, seen)
        shot(second, j.out, "read-second-client")
    finally:
        second.stop()


@step
def helper_setting(j, check):
    """Settings → Helper model lists options and a change persists."""
    w, b = j.window, j.backend
    new_chat(w)
    open_settings(w)
    frame = soft_wait(w, lambda f: (f["state"]["pantheon"]["helper"] or {}).get("options", 0) >= 3, 10) or w.read()
    helper = frame["state"]["pantheon"]["helper"]
    check("helper model lists options", helper and helper["options"] >= 3, helper)
    target = "helper-fork-openai-gpt-6-luna"
    try:
        scroll_to(w, target, "project-new")
        w.click(target)
        wait(w, lambda f: (f["state"]["pantheon"]["helper"] or {}).get("model") == "gpt-6-luna", "helper did not change")
        shot(w, j.out, "helper-luna", settle=0.1)
    except (RuntimeError, AssertionError, OSError, subprocess.SubprocessError) as exc:  # the driver's failures
        check("the Luna helper option is offered", False, f"{exc}; anchors: "
              + str(sorted(k for k in w.read()["anchors"] if k.startswith("helper-"))))
    close_overlay(w)
    options = gw("helper.options")
    check("the gateway stored the helper choice", options["current"] == {"provider": "fork-openai", "model": "gpt-6-luna"},
          options["current"])
    check("config.yaml holds it", "gpt-6-luna" in b.config(), "")
    w = j.restart()
    frame = soft_wait(w, lambda f: (f["state"]["pantheon"]["helper"] or {}).get("model") == "gpt-6-luna", 10)
    check("after a client restart the helper choice is still Luna", frame is not None, r5(w)["helper"])
    open_settings(w)
    try:
        scroll_to(w, "helper-auto-", "project-new")
        w.click("helper-auto-")
        wait(w, lambda f: (f["state"]["pantheon"]["helper"] or {}).get("provider") == "auto", "helper did not reset")
    finally:
        close_overlay(w)
    check("Automatic restored", gw("helper.options")["current"]["provider"] == "auto")


@step
def list_after_restart(j, check):
    """The session list after a client restart: the same chats, in the gateway's activity order."""
    w = j.window
    new_chat(w)
    before = [r["id"] for r in r5(w)["rows"]]
    w = j.restart()
    frame = soft_wait(w, lambda f: len(f["state"]["pantheon"]["rows"]) >= min(len(before), 60), 15) or w.read()
    after = [r["id"] for r in frame["state"]["pantheon"]["rows"]]
    check("the list after a restart has the same chats", set(after[:20]) == set(before[:20]), [before[:10], after[:10]])
    order = list(gateway_rows())
    check("the list follows the gateway's activity order", after[:15] == order[:15], [after[:8], order[:8]])
    shot(w, j.out, "list-after-restart")


@step
def open_elsewhere(j, check):
    """A chat open in another client is in this client's list, with project, unread and running, and opens."""
    w = j.window
    sid = make_chat(w, "Add a share button to the Gimme profile")
    j.chats["elsewhere"] = sid
    new_chat(w)
    # The other client: a second GUI client that opens the chat and starts a slow turn in it.
    other = j.launch("client-b")
    try:
        open_chat(other, sid)
        type_into_draft(other, "take your time and list the share targets")
        press_send(other, "take your time and list the share targets")
        wait(other, lambda f: f["state"]["running"], "the other client's turn did not start", 30)
        shot(other, j.out, "elsewhere-other-client")
        w = j.restart()  # this client connects while the other one holds the chat open
        frame = soft_wait(w, lambda f: sid in {r["id"] for r in f["state"]["pantheon"]["rows"]}, 10) or w.read()
        listed = [r["id"] for r in frame["state"]["pantheon"]["rows"]]
        check("a chat open in another client is in the list", sid in listed, listed[:10])
        row = row_of(w, sid)
        check("it carries its project", row and row["project"] == "Gimme", row)
        frame = soft_wait(w, lambda f: any(r["id"] == sid and r["running"] for r in f["state"]["pantheon"]["rows"]), 8)
        check("it shows as running while the other client's turn runs", frame is not None, row_of(w, sid))
        shot(w, j.out, "elsewhere-running")
        pinned = {r["id"] for r in r5(w)["rows"] if r["pinned"]}
        unpinned = [r["id"] for r in r5(w)["rows"] if r["id"] not in pinned]
        check("it sorts by activity (most recent first)", unpinned[:1] == [sid], unpinned[:5])
        frame = soft_wait(w, lambda f: any(r["id"] == sid and not r["running"] and r["unread"]
                                           for r in f["state"]["pantheon"]["rows"]), 30)
        check("when that turn finishes it shows as unread here", frame is not None, row_of(w, sid))
        shot(w, j.out, "elsewhere-unread")
        frame = open_chat(w, sid)
        check("it opens when clicked, with its transcript", frame["state"]["session"] == sid
              and any("share targets" in t for _, t in frame["state"]["messages"]), frame["state"]["messages"][-2:])
        frame = soft_wait(w, lambda f: "group-Active" in f["anchors"]
                          and any(r["id"] == sid for r in f["state"]["pantheon"]["rows"]), 5)
        check("open here too, it sits under Active", frame is not None)
        shot(w, j.out, "elsewhere-open-here")
        # The chat this client has open is still listed after a list refresh (a turn here refreshes it).
        send(w, "Thanks")
        check("a chat open in both clients stays in the list", sid in rows(w), list(rows(w))[:6])
    finally:
        other.stop()
    # A plain connection holding a chat open (no GUI): same answer from the gateway itself.
    probe = Gateway()
    try:
        held = j.chats.get("gimme2") or sid
        probe.call("session.resume", session_id=held)
        listed = probe.rows()
        check("the gateway lists a chat while a connection views it", held in listed, list(listed)[:8])
    finally:
        probe.close()


@step
def slash_skills(j, check):
    """`/` lists skills above the composer; Tab completes one and sending runs it."""
    w, b = j.window, j.backend
    new_chat(w)
    type_into_draft(w, "/")
    frame = soft_wait(w, lambda f: "real-pair-demo" in f["state"]["slashSkills"], 15) or w.read()
    check("a bare / lists the user's skills", "real-pair-demo" in frame["state"]["slashSkills"],
          frame["state"]["slashSkills"][:8])
    check("the list is drawn above the composer", "composer-slash-popover" in frame["anchors"])
    shot(w, j.out, "slash-open")
    w.ids.type_ascii("real-pair")
    frame = soft_wait(w, lambda f: f["state"]["slashSkills"][:1] == ["real-pair-demo"], 10) or w.read()
    check("typing narrows the list", frame["state"]["slashSkills"][:1] == ["real-pair-demo"],
          frame["state"]["slashSkills"][:8])
    w.ids.key("Escape")
    frame = soft_wait(w, lambda f: not f["state"]["slashSkills"], 5) or w.read()
    check("Escape closes the list and keeps the draft", not frame["state"]["slashSkills"]
          and frame["state"]["draft"] == "/real-pair", frame["state"]["draft"])
    w.ids.type_ascii("-d")
    wait(w, lambda f: f["state"]["slashSkills"][:1] == ["real-pair-demo"], "the list did not reopen", 10)
    w.ids.key("Tab")
    frame = soft_wait(w, lambda f: f["state"]["draft"] == "/real-pair-demo ", 5) or w.read()
    check("Tab completes the skill and closes the list", frame["state"]["draft"] == "/real-pair-demo "
          and not frame["state"]["slashSkills"], frame["state"]["draft"])
    w.ids.type_ascii("check the fixture")
    text = "/real-pair-demo check the fixture"
    w.state(draft=text)
    before = len(w.read()["state"]["messages"])
    press_send(w, text)
    frame = soft_wait(w, lambda f: ["user", text] in f["state"]["messages"][max(0, before - 1):], 30) or w.read()
    check("the bubble shows the typed invocation", ["user", text] in frame["state"]["messages"],
          frame["state"]["messages"][-2:])
    wait(w, lambda f: not f["state"]["running"] and f["state"]["messages"][-1][0] == "assistant",
         "the skill turn did not finish", 40)
    chat = b.chat_to("REAL_PAIR_SKILL_BODY")
    check("the model received the skill's body", chat is not None and "check the fixture" in chat["last_user"],
          chat and chat["last_user"][:300])
    shot(w, j.out, "slash-sent")


# ── runner ──────────────────────────────────────────────────────────────────────────────────


SEED_SESSIONS = """
import json, sys
from hermes_state import SessionDB
spec = json.loads(sys.argv[1])
db = SessionDB()
for s in spec["sessions"]:
    db.create_session(s["id"], "cli")
    for role, text in s["messages"]:
        db.append_message(s["id"], role, text)
    if s.get("title"):
        db.set_session_title(s["id"], s["title"])
for sid in spec["delete"]:
    db.delete_session(sid)
"""


def seed_sessions(sessions, delete=()):
    """Stored chats written straight to the profile's state.db, as an earlier run would have left them."""
    env = {**os.environ, "PYTHONPATH": os.environ["REAL_PAIR_TREE"]}
    subprocess.run([os.environ["REAL_PAIR_PYTHON"], "-B", "-c", SEED_SESSIONS,
                    json.dumps({"sessions": sessions, "delete": list(delete)})],
                   cwd=os.environ["REAL_PAIR_TREE"], env=env, check=True, timeout=120)


def wire_queries(j, since=0.0):
    """``session.list`` queries the client sent after *since* (the stored lookups behind session links)."""
    found = []
    for log in (j.runner.private / "client-a").glob("wire-*.jsonl"):
        for line in log.read_text().splitlines():
            entry = json.loads(line)
            if entry["method"] == "session.list" and '"query"' in entry["params"] and entry["at"] >= since:
                found.append((entry["at"], json.loads(entry["params"]).get("query")))
    return [query for _, query in sorted(found)]


def painted_text(frame):
    return "\n".join((a.get("text") or {}).get("value", "") for n, a in frame["anchors"].items()
                     if n.startswith("transcript-text/"))


def click_link(w, sid):
    from parity_driver import apply_rect
    frame = w.wait(lambda f: f"session-link/{sid}" in f["anchors"], f"no session link to {sid}")
    left, top, right, bottom = apply_rect(frame["anchors"][f"session-link/{sid}"])
    w.ids.move_in_client(w.window, round((left + right) / 2), round((top + bottom) / 2))
    time.sleep(.3)
    w.ids.button(True)
    time.sleep(.05)
    w.ids.button(False)


@step
def session_links(j, check):
    """`@session:` references show their chat's title from the real gateway and open it on click."""
    import secrets
    w, b = j.window, j.backend
    sid = lambda: f"local-{secrets.token_hex(32)}"  # the shape real ids take
    old, long_, md, untitled, deleted, recent, hub = (sid() for _ in range(7))
    missing = sid()
    titles = {
        old: "Quarterly rollback drill for the gateway",
        long_: ("A very long session title at the store's hundred character limit, wrapping "
                "across the line ok so far")[:100],  # MAX_TITLE_LENGTH
        md: "**Fix** `cfg` [x](https://e.x) <b> & _y_ #1",
        recent: "Recent planning chat",
    }
    chat = lambda i, title=None, first=None: {"id": i, "title": title, "messages": [
        ["user", first or f"Opening message for {title or i}"], ["assistant", "Done."]]}
    seeded = [chat(old, titles[old]), chat(long_, titles[long_]), chat(md, titles[md]),
              chat(untitled, first="Untitled chat preview line"), chat(deleted, "Doomed chat")]
    # Ninety newer chats push the five above past the client's first sidebar page (80 rows),
    # so their titles must come from the gateway lookup rather than the loaded list.
    seeded += [chat(f"filler-{i:03d}", f"Filler chat {i:03d}") for i in range(90)]
    seeded.append(chat(recent, titles[recent]))
    user = f"Compare @session:default/{old} with @session:{recent}, please."
    reply = (f"Refs:\n\n"
             f"- First: @session:default/{old}.\n"
             f"- Bare: @session:{old}, again @session:default/{old}!\n"
             f"- Long: @session:default/{long_}\n"
             f"- Markdown: (@session:{md})\n"
             f"- Untitled: \"@session:default/{untitled}\"\n"
             f"- Recent: @session:default/{recent}\n"
             f"- Missing: @session:default/{missing}; deleted: @session:{deleted}\n"
             f"- Other profile: @session:work/{old}\n\n"
             f"Inline `@session:default/{old}` stays code; mail x@session:{old} too. "
             f"A [docs link](https://example.com/docs), https://example.org and @alice.\n\n"
             f"```text\n@session:default/{old}\n```\n")
    seeded.append({"id": hub, "title": "Session links hub", "messages": [["user", user], ["assistant", reply]]})
    seed_sessions(seeded, delete=[deleted])
    w = j.restart()
    before = time.time()
    open_chat(w, hub)
    want = [titles[old], titles[recent], "Untitled:", "Session unavailable", "Session in work"]
    frame = soft_wait(w, lambda f: all(t in painted_text(f) for t in want)
                      and f"session-link/{old}" in f["anchors"] and f"session-link/{long_}" in f["anchors"], 25)
    frame = frame or w.read()
    body = painted_text(frame)
    (j.out / "session-links-body.txt").write_text(body)
    shot(w, j.out, "session-links")
    t_old = titles[old]
    check("profile-qualified token past the first page shows its title", f"First: {t_old}." in body, body[:900])
    check("bare and qualified forms both resolve, punctuation kept", f"Bare: {t_old}, again {t_old}!" in body, body[:900])
    check("very long title shows whole", " ".join(titles[long_].split()) in body, body[:900])
    check("markdown/special title shows literally", f"({' '.join(titles[md].split())})" in body, body[:900])
    # A directly seeded row has no stored preview, so it reads as the sidebar would: Untitled.
    check("untitled chat reads as the sidebar would", "Untitled: \"Untitled\"" in body, body[:900])
    check("loaded chat shows its title", f"Recent: {titles[recent]}" in body, body[:900])
    check("missing and deleted read Session unavailable",
          "Missing: Session unavailable; deleted: Session unavailable" in body, body[:900])
    check("another profile's chat reads quietly", "Other profile: Session in work" in body, body[:900])
    check("user message references resolve", f"Compare {t_old} with {titles[recent]}, please." in body, body[:900])
    check("inline code and addresses stay literal",
          f"@session:default/{old}" in body and f"x@session:{old}" in body, body[:900])
    check("ordinary links and mentions untouched", "docs link" in body and "https://example.org" in body
          and "@alice" in body, body[:900])
    dead = [x for x in (missing, deleted, untitled) if f"session-link/{x}" in frame["anchors"]]
    check("dead references are not links; live ones are", dead == [untitled]
          and all(f"session-link/{x}" in frame["anchors"] for x in (old, long_, md, recent)),
          sorted(k for k in frame["anchors"] if k.startswith("session-link/")))
    queries = wire_queries(j, before)
    check("each unseen id asks the gateway once, whatever its form",
          len(queries) == len(set(queries)) and recent not in queries and hub not in queries, queries)
    # Re-render: visit another chat and come back.
    open_chat(w, recent)
    open_chat(w, hub)
    time.sleep(3)
    again = wire_queries(j, before)
    check("re-render and revisit ask nothing again", again == queries, [queries, again])
    click_link(w, old)
    opened = soft_wait(w, lambda f: f["state"]["session"] == old, 10)
    check("clicking a gateway-resolved link opens that chat", opened is not None, w.read()["state"]["session"])
    shot(w, j.out, "session-links-opened")

    # Streaming: 3-character deltas split every token; the raw id never paints, no partial id is asked for.
    stream = (f"Streaming refs: @session:default/{old} then @session:{recent}, "
              f"and @session:default/{missing} end.")
    b.set_control("model.json", {"reply": stream, "chunk": 3, "delay": 6})
    try:
        new_chat(w)
        type_into_draft(w, "stream some links")
        before_stream = time.time()
        press_send(w, "stream some links")
        raw, links, frames = [], set(), 0
        deadline = time.monotonic() + 40
        while time.monotonic() < deadline:
            f = w.read()
            frames += 1
            text = painted_text(f)
            if "@session:" in text:
                raw.append(text[-160:])
            links |= {k.removeprefix("session-link/") for k in f["anchors"] if k.startswith("session-link/")}
            if not f["state"]["running"] and f["state"]["messages"] and f["state"]["messages"][-1][0] == "assistant":
                break
            time.sleep(0.03)
        final = painted_text(w.read())
        check("streamed tokens never paint raw", not raw, raw[:3])
        check("streaming links only whole ids", links <= {old, recent}, sorted(links))
        partial = [q for q in wire_queries(j, before_stream) if q not in (old, recent, missing)]
        check("no lookup for a partial id", not partial, partial)
        check("streamed reply settles to titles",
              f"Streaming refs: {t_old} then {titles[recent]}, and Session unavailable end." in final,
              [final[-300:], frames])
        shot(w, j.out, "session-links-streamed")
    finally:
        b.set_control("model.json", None)


def stored_count(sid, text):
    """How many saved user rows of the chat are exactly *text*."""
    snapshot = gw("session.resume", session_id=sid, display_projection=False)
    rows = [m for m in snapshot.get("messages", []) if m.get("role") == "user"]
    return sum(_row_text(m).strip() == text for m in rows)


def _row_text(message):
    body = message.get("text") or message.get("content") or ""
    return "".join(part.get("text", "") for part in body) if isinstance(body, list) else body


def drop_connection(window):
    """Kill the client's bridge, which is its whole connection to the gateway."""
    children = subprocess.run(["pgrep", "-P", str(window.proc.pid), "-f", "real_pair_bridge|bridge.py"],
                              capture_output=True, text=True, check=False, timeout=10).stdout.split()
    assert children, "the client has no bridge process"
    for pid in children:
        subprocess.run(["pkill", "-KILL", "-P", pid], check=False, timeout=10)
        with contextlib.suppress(ProcessLookupError):  # it follows its bridge out
            os.kill(int(pid), signal.SIGKILL)


@step
def delivery(j, check):
    """docs/delivery-contract.md with the real client and gateway: whatever breaks while a message or a
    steer is on its way, it is saved once, shown once and reaches the model, and nobody presses Retry."""
    w, b = j.window, j.backend

    def landed(w, sid, text, how, seconds=90):
        deadline = time.monotonic() + seconds
        count = heard = shown = failed = 0
        while time.monotonic() < deadline:
            frame = w.read()
            failed += "composer-send-failed" in frame["anchors"]
            shown = sum(role == "user" and body == text for role, body in frame["state"]["messages"])
            try:
                count = stored_count(sid, text)
            except (RuntimeError, queue.Empty, OSError):
                count = 0
            heard = any(any(text in user for user in call["users"]) for call in b.model_calls())
            if count == 1 and heard and shown == 1 and not frame["state"]["running"]:
                break
            time.sleep(0.5)
        time.sleep(4)  # a late second copy would land here
        frame = w.read()
        count = stored_count(sid, text)
        shown = sum(role == "user" and body == text for role, body in frame["state"]["messages"])
        check(f"{how}: saved exactly once", count == 1, f"{count} saved")
        check(f"{how}: reached the model", heard)
        check(f"{how}: shown exactly once", shown == 1, frame["state"]["messages"][-6:])
        check(f"{how}: never asked for a manual Retry", not failed, failed)
        check(f"{how}: nothing left waiting", not (frame["state"].get("optimisticSend") or {}).get("visible")
              and all(tab["outbox"] == 0 for tab in frame["state"]["navigationTabs"]), frame["state"]["navigationTabs"])
        shot(w, j.out, "delivery-" + how.replace(" ", "-"))

    def frozen_send(w, text):
        type_into_draft(w, text)
        b.signal(signal.SIGSTOP)  # the send leaves the client and nobody reads it
        press_send(w, text)
        time.sleep(0.5)

    new_chat(w)
    sid = send(w, "Start the delivery chat")

    text = "Sent as the connection dropped"
    frozen_send(w, text)
    drop_connection(w)
    b.signal(signal.SIGCONT)
    landed(w, sid, text, "connection dropped mid-send")

    text = "Sent to a frozen gateway"
    frozen_send(w, text)
    time.sleep(25)
    shot(w, j.out, "delivery-frozen-waiting")
    b.signal(signal.SIGCONT)
    landed(w, sid, text, "gateway frozen 25 s")

    text = "Sent as the gateway was killed"
    frozen_send(w, text)
    b.kill()
    time.sleep(2)
    shot(w, j.out, "delivery-killed-waiting")
    b.start()
    landed(w, sid, text, "gateway killed mid-send")

    for text, how, before in (("Steer just before the kill", "gateway killed after a steer", False),
                              ("Steer into the kill", "gateway killed mid-steer", True)):
        slow = f"Please take your time with this, {how}"
        type_into_draft(w, slow)
        press_send(w, slow)
        w.wait(lambda f: f["state"]["running"], "the slow turn did not start")
        time.sleep(1)
        type_into_draft(w, text)
        if before:
            b.signal(signal.SIGSTOP)
        press_send(w, text)
        time.sleep(0.5 if before else 1.5)
        b.kill()
        b.start()
        landed(w, sid, text, how)
        check(f"{how}: the interrupted message is still saved once", stored_count(sid, slow) == 1,
              stored_count(sid, slow))

    text = "Sent as the app was killed"
    frozen_send(w, text)
    w.proc.kill()
    w.proc.wait(timeout=10)
    b.signal(signal.SIGCONT)
    w = j.restart()
    if w.read()["state"]["session"] != sid:
        open_chat(w, sid)
    landed(w, sid, text, "app killed mid-send")


@step
def always_send(j, check):
    real_pair_always_send.always_send(j, check, sys.modules[__name__])


class Stillness:
    """Every painted element's place, sampled while the connection breaks and comes back. A *move* is a
    frame in which something on screen before and after it changed place or size by 1 px or more."""

    def __init__(self, window):
        self.window, self.frames, self.done = window, [], threading.Event()
        self.thread = threading.Thread(target=self._sample, daemon=True)

    def _sample(self):
        last, began = None, time.monotonic()
        while not self.done.wait(0.008):
            try:
                raw = self.window.observe.read_text(encoding="utf-8")
                if raw == last:
                    continue
                frame = json.loads(raw)
            except (OSError, ValueError):
                continue
            last = raw
            self.frames.append((time.monotonic() - began, frame["state"]["boot"],
                                {name: anchor["rect"] for name, anchor in frame["anchors"].items()},
                                (frame["anchors"].get("connection-status") or {}).get("text")))

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.done.set()
        self.thread.join(timeout=5)

    def report(self):
        moves, gone, seen = [], set(), self.frames[0][2] if self.frames else {}
        for (_, _, old, _), (at, boot, new, _) in zip(self.frames, self.frames[1:]):
            moved = {name: [round((b - a) / 64, 1) for a, b in zip(old[name], new[name])]
                     for name in old.keys() & new.keys()
                     if name != "turn-progress-flow"  # the running light's own animation
                     and any(abs(b - a) >= 64 for a, b in zip(old[name], new[name]))}
            if moved:
                moves.append({"at": round(at, 2), "boot": boot, "moved": moved})
            gone |= seen.keys() - new.keys()
        labels = [(round(at, 2), text["label"]) for at, _, _, text in self.frames if text]
        return {"frames": len(self.frames), "moves": moves, "gone": sorted(gone), "labels": labels}


@step
def calm_reconnect(j, check):
    """docs/delivery-contract.md §6: a blip shows nothing, a longer outage says so quietly, and the chat,
    the draft and every control stay where they were until the gateway answers again."""
    w, b = j.window, j.backend

    def measured(how, broken, still):
        held = w.read()["state"]["draft"]
        with Stillness(w) as still_life:
            time.sleep(0.3)
            broken()
            wait(w, lambda f: f["state"]["boot"] == "ready" and f["state"]["session"] == sid,
                 f"{how}: the chat did not come back", 60)
            time.sleep(3)
        report = still_life.report()
        (j.out / f"stillness-{how.replace(' ', '-')}.json").write_text(json.dumps(report, indent=1))
        print(f"STEP {how}: {len(report['moves'])} moves, {len(report['gone'])} elements dropped out", flush=True)
        if still:
            # The notice stands in for the activity pill, in a row of fixed height, and grows its button.
            moves = [move for move in report["moves"] if move["moved"].keys() - {"connection-status"}]
            gone = [name for name in report["gone"]
                    if name != "composer-activity-pill" and not name.startswith("session-activity/")]
            check(f"{how}: nothing moved", not moves, moves[:3])
            check(f"{how}: nothing dropped out", not gone, gone)
        check(f"{how}: the draft is untouched", w.read()["state"]["draft"] == held)
        return report

    def outage():
        b.kill()
        for after, name in ((1.0, "blip"), (3.0, "reconnecting"), (14.0, "long")):
            time.sleep(after)
            shot(w, j.out, f"calm-{name}", settle=0, park=False)
        b.start()

    new_chat(w)
    for text in ("Start the calm chat", "Tell me a little more", "And one last thing"):
        sid = send(w, text)
    type_into_draft(w, "A thought I have not sent")
    w.ids.move(0, 0)
    time.sleep(4)  # the last reply's own settling is not the outage's
    shot(w, j.out, "calm-before")
    report = measured("a dropped socket", lambda: drop_connection(w), True)
    check("a dropped socket: no notice within the first 2 s", not report["labels"], report["labels"][:2])
    report = measured("a gateway restart", outage, True)
    first = report["labels"][0] if report["labels"] else None
    check("a gateway restart: the notice waits 2 s", first is not None and first[0] >= 2, first)
    check("a gateway restart: one steady notice", len({label for _, label in report["labels"]}) == 1,
          sorted({label for _, label in report["labels"]}))
    shot(w, j.out, "calm-after")

    slow = "Please take your time with this calm one"
    type_into_draft(w, slow)
    press_send(w, slow)
    w.wait(lambda f: f["state"]["running"], "the slow turn did not start")
    type_into_draft(w, "Typed while it works")
    time.sleep(1.5)
    measured("a drop mid-turn", lambda: drop_connection(w), False)
    shot(w, j.out, "calm-mid-turn")
    wait(w, lambda f: not f["state"]["running"], "the slow turn did not finish", 60)
    check("a drop mid-turn: the message is saved once", stored_count(sid, slow) == 1, stored_count(sid, slow))


@step
def stalled_boards(j, check):
    """A GenUI board through failing reads: loaded blocks stay as they were and come back up to date by
    themselves; a board that never loaded says so once, steadily, and its Retry works."""
    real_pair_boards.stalled_boards(j, check, sys.modules[__name__])


@step
def quiet_notifications(j, check):
    """The gateway's own gate end to end: a finished turn is silent, a question it leaves shows once, Yes from
    the toast and from the system's notification reaches that chat, and a clear elsewhere removes it here."""
    from notifications_acceptance import Scene
    try:
        gw("notifications.list")
    except RuntimeError as refused:
        print(f"STEP quiet_notifications: skipped, no notification gate here ({refused})", flush=True)
        return
    w = j.window
    scene = Scene(w, j.out, j.out / "notice.log")
    park = make_chat(w, "a chat to park on while others ask")

    def notices(system=False):
        return w.read()["state"]["notices"]["system" if system else "toasts"]

    def asks(text, reply):
        j.backend.set_control("model.json", {"reply": reply, "delay": 6})
        sid = finish_hidden(w, j, text, park)
        gateway_until(lambda r: sid in r and not r[sid]["running"] and r[sid]["message_count"] >= 2, 40)
        j.backend.set_control("model.json", {})
        return sid

    def heard(sid):
        said = gw("session.resume", session_id=sid, display_projection=False)["messages"]
        return [_row_text(row) for row in said if row.get("role") == "user" and _row_text(row).startswith("Yes")]

    def shows(system=False):
        return soft_wait(w, lambda f: len(f["state"]["notices"]["system" if system else "toasts"]) == 1, 30)

    def empty():
        return soft_wait(w, lambda f: not f["state"]["notices"]["toasts"] and not f["state"]["notices"]["system"], 15)

    with scene.service():
        asks("tidy the changelog", "The changelog is tidy.")
        time.sleep(5)
        check("a finished turn shows nothing", not notices() and not notices(True), w.read()["state"]["notices"])

        sid = asks("prepare the merge", "The branch is ready. Should I merge PR #131 into beta?")
        check("a question it leaves shows one toast", shows() is not None, w.read()["state"]["notices"])
        found = notices()[0]
        check("the toast carries the gateway's words", found["title"].startswith("Needs You: ")
              and found["body"] == "Should I merge PR #131 into beta?" and found["answers"] == 2, found)
        check("the system shows nothing while the window is focused", not scene.system()["notified"], scene.system())
        shot(w, j.out, "notice-toast")
        w.click(f"notice-yes/{found['id']}")
        check("the answered toast leaves", empty() is not None, w.read()["state"]["notices"])
        gateway_until(lambda r: r[sid]["message_count"] >= 4, 40)
        check("Yes reached that chat once", len(heard(sid)) == 1, heard(sid))

        asks("prepare the tag", "The tag is ready. Should I push tag v9?")
        check("a second question shows", shows() is not None, w.read()["state"]["notices"])
        gw("notifications.clear", ids=[notices()[0]["id"]], reason="dismissed")
        check("a clear from another client removes it here", empty() is not None, w.read()["state"]["notices"])

        j.backend.set_control("model.json", {"reply": "The export is ready. Should I send it?", "delay": 8})
        sid = finish_hidden(w, j, "prepare the export", park)
        scene.focus(False)
        check("not focused, the system shows it", shows(True) is not None, w.read()["state"]["notices"])
        j.backend.set_control("model.json", {})
        shown = scene.system()["notified"]
        check("and only the system, once", len(shown) == 1 and not notices(), shown)
        scene.press(shown[0]["number"], action="choice:yes")
        check("the answered system notification leaves", empty() is not None, w.read()["state"]["notices"])
        gateway_until(lambda r: r[sid]["message_count"] >= 4, 40)
        check("the system's Yes reached that chat once", len(heard(sid)) == 1, heard(sid))
        scene.focus(True)


def _cron(code):
    """Run *code* against this run's own job store, in a fresh interpreter; it prints JSON."""
    done = subprocess.run([os.environ["REAL_PAIR_PYTHON"], "-B", "-c", "import json\nfrom cron import jobs\n" + code],
                          cwd=os.environ["REAL_PAIR_TREE"], capture_output=True, text=True, timeout=60, check=True,
                          env={**os.environ, "PYTHONPATH": os.environ["REAL_PAIR_TREE"]})
    return json.loads(done.stdout.strip().splitlines()[-1])


@step
def job_chat(j, check):
    """A job's page has its own chat: it reads that job, changes it, is still there later, and is in no list."""
    w = j.window
    job = _cron("print(json.dumps(jobs.create_job(prompt='Collect the sample headlines.', schedule='every 2h',"
                " name='Throwaway digest')['id']))")

    def stored():
        return _cron(f"print(json.dumps(jobs.get_job({job!r}), default=str))")

    earlier = make_chat(w, "an ordinary chat")
    before = stored()["schedule_display"]

    def open_job():
        w.click("sidebar-routines")
        w.wait(lambda f: "routine-row" in f["anchors"], "the job is not listed")
        w.click("routine-row")
        return wait(w, lambda f: "job-chat" in f["anchors"] and "draft" in f["anchors"]
                    and f["state"]["session"] not in (None, earlier), "the job's page has no chat")

    def say(text):
        w.click("draft")
        w.ids.type_ascii(text)
        w.state(draft=text)
        press_send(w, text)
        return wait(w, lambda f: ["user", text] in f["state"]["messages"] and not f["state"]["running"]
                    and f["state"]["messages"][-1][0] == "assistant", f"no reply to: {text}", 60)

    sid = open_job()["state"]["session"]
    shot(w, j.out, "job-chat-new")
    j.backend.set_control("model.json", {"reply": "It now runs every 6 hours.", "calls": [
        ["this_job", {"action": "setup"}], ["cronjob_manage", {"action": "update", "job_id": job, "schedule": "every 6h"}]]})
    say("run it every six hours")
    read, changed = j.backend.model_calls("tools")[-1]["results"]
    check("the chat read this job's setup", job in read and "sample headlines" in read, read[:400])
    check("the chat changed this job", stored()["schedule_display"] != before and "360" in stored()["schedule_display"],
          [stored()["schedule_display"], changed[:400]])
    first = j.backend.chat_to("run it every six hours")["last_user"]
    check("the model is told which job", job in first and "Throwaway digest" in first, first[-600:])
    shot(w, j.out, "job-chat-changed")
    j.backend.set_control("model.json", {})
    say("thanks")
    again = j.backend.chat_to("thanks")["last_user"]
    check("and told once, not on every turn", job not in again, again[-600:])
    check("it is in no chat list", sid not in gateway_rows(), sorted(gateway_rows()))
    w.click("routine-back")
    check("leaving gives the keys back", soft_wait(w, lambda f: f["state"]["session"] == earlier) is not None,
          w.read()["state"]["session"])
    w.click("close")
    w = j.restart()
    earlier = w.read()["state"]["session"]
    found = open_job()["state"]["session"]
    kept = soft_wait(w, lambda f: any("every six hours" in text for _, text in f["state"]["messages"]))
    check("the same conversation is there after a restart", found == sid and kept is not None, [found, sid])
    shot(w, j.out, "job-chat-kept")
    w.click("draft")
    w.ids.type_ascii("/new")
    # Enter before the lookup settles is queued for the completion, not run.
    wait(w, lambda f: f["state"]["draft"] == "/new" and f["state"]["slash"]["answered"] == "/new",
         "the /new lookup did not settle")
    w.ids.key("Return")
    check("/new clears it in place", soft_wait(w, lambda f: not f["state"]["messages"] and "job-chat" in f["anchors"])
          is not None, w.read()["state"]["messages"])
    say("hello again")
    check("the cleared chat still knows its job", job in j.backend.chat_to("hello again")["last_user"], None)
    shot(w, j.out, "job-chat-reset")
    w.click("routine-back")
    w.click("close")
    _cron(f"print(json.dumps(jobs.remove_job({job!r}), default=str))")


@step
def named_agents(j, check):
    """A manager and the thread it starts each have a name, know it, and keep it."""
    w, b = j.window, j.backend
    folder = Path(os.environ["HOME"]) / "GitHub" / "named"
    folder.mkdir(parents=True, exist_ok=True)
    pid = gw("projects.create", name="Pantheon", folders=[str(folder)], primary_path=str(folder))["project"]["id"]
    found = gw("projects.manager.resolve", project_id=pid)
    boss, manager = found["manager_name"], found["session_id"]
    check("the manager has a name", bool(boss), found)
    # A project another client made is read when the app opens.
    w = j.restart()
    w.click("projects-menu")
    w.click("projects-menu-item:Pantheon")
    w.wait(lambda f: "pm-stage" in f["anchors"] and f["state"]["session"] == manager, "the project did not open")
    w.click("draft")
    w.wait(lambda f: f["state"]["draftFocused"], "the manager's composer did not take focus")
    title = "Make Sidebar red when offline"
    b.set_control("model.json", {"reply": "Started.", "when": "start the sidebar", "calls": [
        ["project_thread", {"title": title, "brief": "Paint it red while offline."}]]})
    type_into_draft(w, "start the sidebar")
    press_send(w, "start the sidebar")
    deadline = time.monotonic() + 60
    while not (cards := gw("projects.board.list", project_id=pid)["cards"]) and time.monotonic() < deadline:
        time.sleep(0.5)
    card = cards[0] if cards else {}
    sid, agent = card.get("session_id"), card.get("agent_name")
    check("its thread has another agent's name", agent and agent != boss, card)

    def receipts():
        return "".join("".join(c["results"]) for c in b.model_calls("tools"))

    while str(agent) not in receipts() and time.monotonic() < deadline:
        time.sleep(0.3)
    check("the manager's thread receipt names the agent", str(agent) in receipts(), receipts()[-600:])
    b.set_control("model.json", {})

    def heard(typed):
        deadline = time.monotonic() + 40
        while (chat := b.chat_to(typed)) is None and time.monotonic() < deadline:
            time.sleep(0.3)
        return chat["last_user"] if chat else ""

    check("the thread agent is told its name", f"You are {agent}," in heard("Paint it red while offline."),
          heard("Paint it red while offline.")[-600:])
    type_into_draft(w, "who is working for you")
    press_send(w, "who is working for you")
    told = heard("who is working for you")
    context = "".join(b.chat_to("who is working for you")["users"])
    check("the manager is told its own name once, and its agent's", context.count(f"You are {boss},") == 1
          and f'"agent": "{agent}"' in told, context[-1500:])
    w.click(f"board-card:{title}")
    w.wait(lambda f: "pm-thread-title" in f["anchors"], "the card did not open its thread")
    shot(w, j.out, "named-agent-thread-pane", settle=1)
    w.click("pm-thread-back")
    w.wait(lambda f: "pm-thread" not in f["anchors"], "the thread did not close")
    shot(w, j.out, "named-agent-project-page", settle=1)
    w.ids.key("Escape")
    w.wait(lambda f: not f["state"]["board"]["open"], "Escape did not close the project page")

    def row(name):
        return soft_wait(w, lambda f: any(r["id"] == sid and r["project"] == "Pantheon" and r["agent"] == agent
                                          and r["title"] == name for r in f["state"]["pantheon"]["rows"]))

    check("the sidebar has Project / Agent / Thread", row(title) is not None, row_of(w, sid))
    open_chat(w, sid)
    tile = next((t for t in w.read()["state"]["pantheon"]["tiles"] if t["sid"] == sid), {})
    check("the header has Project / Agent / Thread",
          (tile.get("project"), tile.get("agent"), tile.get("title")) == ("Pantheon", agent, title), tile)
    shot(w, j.out, "named-agent-row-and-header")
    open_menu(w, sid)
    w.click("menu-rename")
    w.wait(lambda f: f["state"]["pantheon"]["renaming"] == sid, "inline rename did not start")
    w.ids.type_ascii("crimson sidebar")  # over the selected title
    w.ids.key("Return")
    stored = gateway_until(lambda r: r.get(sid, {}).get("title") == "crimson sidebar").get(sid, {})
    check("a rename keeps the agent", (stored.get("title"), stored.get("agent_name")) == ("crimson sidebar", agent)
          and row("crimson sidebar") is not None, [stored, row_of(w, sid)])
    b.stop()
    b.start()
    kept, = gw("projects.board.list", project_id=pid)["cards"]
    check("both names survive a gateway restart", (kept["agent_name"], kept["title"]) == (agent, "crimson sidebar")
          and gw("projects.manager.resolve", project_id=pid)["manager_name"] == boss, kept)
    w = j.restart()
    check("and the reopened app shows them", row("crimson sidebar") is not None, row_of(w, sid))


@step
def agent_messages(j, check):
    """Two project threads message each other; each shows the other's words under its name."""
    b = j.backend
    folder = Path(os.environ["HOME"]) / "GitHub" / "messages"
    folder.mkdir(parents=True, exist_ok=True)
    pid = gw("projects.create", name="Messages", folders=[str(folder)], primary_path=str(folder))["project"]["id"]
    manager = gw("projects.manager.resolve", project_id=pid)["session_id"]
    w = j.restart()
    w.click("projects-menu")
    w.click("projects-menu-item:Messages")
    w.wait(lambda f: "pm-stage" in f["anchors"] and f["state"]["session"] == manager, "the project did not open")
    w.click("draft")
    w.wait(lambda f: f["state"]["draftFocused"], "the manager's composer did not take focus")
    briefs = {"Voice": "Work on the voice part.", "Screen": "Work on the screen part."}
    b.set_control("model.json", {"reply": "Started.", "when": "start both", "calls": [
        ["project_thread", {"title": title, "brief": brief}] for title, brief in briefs.items()]})
    type_into_draft(w, "start both")
    press_send(w, "start both")

    def heard(typed, seconds=60):
        deadline = time.monotonic() + seconds
        while (chat := b.chat_to(typed)) is None and time.monotonic() < deadline:
            time.sleep(0.3)
        return chat["last_user"] if chat else ""

    check("both threads started", all(heard(brief) for brief in briefs.values()), briefs)
    cards = {card["title"]: card for card in gw("projects.board.list", project_id=pid)["cards"]}
    voice, screen = cards["Voice"], cards["Screen"]
    w.ids.key("Escape")
    w.wait(lambda f: not f["state"]["board"]["open"], "Escape did not close the project page")

    def tell(sender, to, typed, text):
        b.set_control("model.json", {"reply": "Sent.", "when": typed, "calls": [
            ["desktop_project", {"action": "message", "name": to["agent_name"], "text": text}]]})
        open_chat(w, sender["session_id"])
        w.click("draft")
        type_into_draft(w, typed)
        press_send(w, typed)
        got = heard(text)
        check(f"{to['title']} is told an agent wrote it, not the user", "not from the user" in got
              and sender["agent_name"] in got, got[-600:] or b.model_calls("tools")[-1:])
        open_chat(w, to["session_id"])

        def shown(frame):
            return [a["text"] for name, a in frame["anchors"].items()
                    if name.startswith("agent-message/") and a.get("text")]

        frame = soft_wait(w, lambda f: {"text": text, "sender": sender["agent_name"], "project": None} in shown(f))
        check(f"{to['title']} shows it under the sender's name", frame is not None, shown(w.read()))
        shot(w, j.out, f"agent-message-to-{to['title'].lower()}", settle=1)

    tell(voice, screen, "ask about the port", "Which port does the screen use?")
    tell(screen, voice, "answer about the port", "The screen uses port 9.")
    b.set_control("model.json", {})


@step
def agent_messages_across(j, check):
    """Agents in two projects message and answer, the recipient idle and then mid-turn. Both threads show
    both sides, live and after the gateway and the app restart, and nothing asks for the user."""
    from parity_driver import apply_rect
    b = j.backend
    cards = {}
    for name, task in (("Alpha", "Build the alpha parser"), ("Beta", "Build the beta importer")):
        folder = Path(os.environ["HOME"]) / "GitHub" / name
        folder.mkdir(parents=True, exist_ok=True)
        pid = gw("projects.create", name=name, folders=[str(folder)])["project"]["id"]
        card = gw("projects.board.save", project_id=pid, id=name, body=task)["card"]
        gw("projects.board.act", project_id=pid, id=name, action="triage", revision=card["revision"])
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            card, = gw("projects.board.list", project_id=pid)["cards"]
            if card["session_id"] and card["status"] not in ("todo", "triage", "running"):
                break
            time.sleep(0.5)
        cards[name] = card
    alpha, beta = (cards[name]["session_id"] for name in ("Alpha", "Beta"))
    names = {alpha: cards["Alpha"]["agent_name"], beta: cards["Beta"]["agent_name"]}
    homes = {alpha: "Alpha", beta: "Beta"}
    check("each project has a thread with a named agent", all(names) and all(names.values()), cards)
    w = j.restart()

    def say(to, text):
        return [["desktop_project", {"action": "message", "name": to, "text": text}]]

    def texts(frame, prefix):
        return [a["text"] for name, a in frame["anchors"].items() if name.startswith(prefix) and a.get("text")]

    def shows(sid, other, text, sent):
        """The row in *sid*'s open thread for *text*, named after the other agent and its project."""
        prefix = f"agent-message-sent/{other}" if sent else "agent-message/"
        who = {"to" if sent else "sender": names[other], "project": homes[other], "text": text}
        match = lambda f: any(who.items() <= row.items() for row in texts(f, prefix))
        side = "sent" if sent else "received"
        found = soft_wait(w, match, 5)
        for _ in range(12):  # only rows in view are painted, and the thread opens at its end
            if found:
                break
            left, top, right, bottom = apply_rect(w.read()["anchors"]["transcript-viewport"])
            w.ids.move_in_client(w.window, round((left + right) / 2), round((top + bottom) / 2))
            for pressed in (True, False):
                w.ids.xtest.XTestFakeButtonEvent(w.ids.display, 4, pressed, 0)
            w.ids.lib.XFlush(w.ids.display)
            found = soft_wait(w, match, 0.5)
        check(f"{homes[sid]} shows what it {side}: {text}", found is not None, texts(w.read(), "agent-message"))

    def alone(sid):
        """*sid* in the only pane, so every row read is its own."""
        new_chat(w)
        open_chat(w, sid)

    def said(sid, text):
        rows = gw("session.resume", session_id=sid)["messages"]
        return any(row.get("role") == "assistant" and text in _row_text(row) for row in rows)

    def until(sid, text, seconds=60):
        deadline = time.monotonic() + seconds
        while not (done := said(sid, text)) and time.monotonic() < deadline:
            time.sleep(0.5)
        return done

    b.set_control("model.json", [
        {"when": "START-IDLE", "calls": say(beta, "QUESTION-IDLE which schema?"), "reply": "Asked Beta."},
        {"when": "QUESTION-IDLE", "calls": say(alpha, "ANSWER-IDLE version two"), "reply": "Answered Alpha."},
        {"when": "ANSWER-IDLE", "reply": "Alpha has it, idle."}])
    alone(alpha)
    type_into_draft(w, "START-IDLE")
    press_send(w, "START-IDLE")
    check("the answer reached an idle recipient's sender", until(alpha, "Alpha has it, idle."))
    shows(alpha, beta, "ANSWER-IDLE version two", False)
    shows(alpha, beta, "QUESTION-IDLE which schema?", True)
    shot(w, j.out, "across-idle-alpha", settle=1)
    alone(beta)
    shows(beta, alpha, "ANSWER-IDLE version two", True)
    shows(beta, alpha, "QUESTION-IDLE which schema?", False)
    shot(w, j.out, "across-idle-beta", settle=1)

    b.set_control("model.json", [
        {"when": "BUSY", "delay": 14, "reply": "Beta finished its long turn."},
        {"when": "START-MID", "calls": say(beta, "QUESTION-MID which port?"), "reply": "Asked Beta again."},
        {"when": "QUESTION-MID", "calls": say(alpha, "ANSWER-MID port nine"), "reply": "Answered Alpha again."},
        {"when": "ANSWER-MID", "reply": "Alpha has it, mid-turn."}])
    type_into_draft(w, "BUSY")
    press_send(w, "BUSY")
    wait(w, lambda f: f["state"]["running"], "Beta's long turn did not start")
    gw("prompt.submit", session_id=alpha, input_id=str(uuid.uuid4()), text="START-MID")
    waiting = soft_wait(w, lambda f: f["state"]["running"] and "queued-preview/0" in f["anchors"], 10)
    check("a message to a busy agent waits above its composer", waiting is not None,
          sorted(k for k in w.read()["anchors"] if "queued" in k))
    shot(w, j.out, "across-mid-queued", settle=0.3)
    check("the answer came after the busy turn", until(alpha, "Alpha has it, mid-turn."))
    order = [_row_text(row) for row in gw("session.resume", session_id=beta)["messages"]]
    at = [next((i for i, text in enumerate(order) if part in text), -1)
          for part in ("Beta finished its long turn.", "QUESTION-MID")]
    check("the message did not cut into the running turn", 0 <= at[0] < at[1], at)
    shows(beta, alpha, "ANSWER-MID port nine", True)
    shows(beta, alpha, "QUESTION-MID which port?", False)
    check("nothing is left waiting", soft_wait(w, lambda f: "queued-preview/0" not in f["anchors"], 5) is not None)
    shot(w, j.out, "across-mid-beta", settle=1)

    notices = w.read()["state"]["notices"]
    check("no notification was shown", not notices["toasts"] and not notices["system"], notices)
    groups = {group["key"]: group["count"] for group in gw("home.attention")["groups"]}
    check("nothing needs the user", groups.get("needs_you") == 0, groups)

    b.set_control("model.json", {})
    b.stop()
    b.start()
    w = j.restart()
    for sid, other, asked, answered in ((alpha, beta, True, False), (beta, alpha, False, True)):
        alone(sid)
        for text, sent in (("ANSWER-MID port nine", answered), ("QUESTION-MID which port?", asked),
                           ("ANSWER-IDLE version two", answered), ("QUESTION-IDLE which schema?", asked)):
            shows(sid, other, text, sent)
        shot(w, j.out, f"across-reloaded-{homes[sid].lower()}", settle=1)


@step
def conclave(j, check):
    real_pair_conclave.conclave(j, check, sys.modules[__name__])


@step
def main_chat(j, check):
    real_pair_main_chat.main_chat(j, check, sys.modules[__name__])


STEPS["user_bubble"] = lambda j, check: real_pair_user_bubble.user_bubble(j, check, sys.modules[__name__])


@step
def subagent_bar(j, check):
    real_pair_main_chat.subagent_bar(j, check, sys.modules[__name__])


@step
def artifacts(j, check):
    """What several threads made is on one page, and a report asked for in a thread opens from both places."""
    w, b = j.window, j.backend
    made = j.out / "tmp" / "made"
    made.mkdir(parents=True, exist_ok=True)
    shutil.copy(Path(os.environ["REAL_PAIR_TREE"]) / "apps/desktop-gpui/assets/brand/pantheon-mark.png", made / "mockup.png")
    (made / "tides.html").write_text("<title>Tide table</title><h1>Tides</h1>")
    threads = []

    def ask(text):
        w.click("new-chat")
        w.state(session=None)
        return send(w, text)

    for text, name in (("draw the mockup", "mockup.png"), ("build the tide page", "tides.html")):
        b.set_control("model.json", {"reply": f"Here it is.\n\nMEDIA:{made / name}"})
        threads.append(ask(text))
    b.set_control("model.json", {"reply": "Here is the report.\n\nMEDIA:{report}", "calls": [["create-report", {
        "title": "Search answers four times faster", "summary": "The index now fits in memory.",
        "stats": [{"label": "Search time", "value": 40, "before": 160, "unit": "ms", "better": "lower"}],
        "sections": [
            {"heading": "What changed", "text": "The index is read once.", "chart": {
                "type": "bar", "title": "Search time by run", "unit": "ms", "labels": ["Before", "After"],
                "series": [{"name": "p50", "values": [160, 40]}], "source": "bench output in this thread"}},
            {"heading": "How it looks", "images": [{"path": str(made / "mockup.png"), "caption": "The new page"}]}]}]]})
    sid = ask("create a report")
    threads.append(sid)
    result = b.model_calls("tools")[-1]["results"][-1]
    path = re.search(r'"report": "([^"]+)"', result.replace('\\\\"', '"'))
    path = path.group(1) if path else ""
    page = Path(path).read_text(encoding="utf-8") if path else ""
    check("create-report wrote one page with the chart and the picture in it",
          "Search answers four times faster" in page and "<svg" in page and "data:image/png;base64," in page, result[:400])
    shot(w, j.out, "report-in-thread")
    opened = lambda f: f["state"]["files"]["opened"] == [path, False]
    link = next((k for k in w.read()["anchors"] if k.startswith("media-")), None)
    if link:
        w.click(link)
    check("the report opens from its thread", link and soft_wait(w, opened, 5) is not None,
          [link, w.read()["state"]["files"], sorted(k for k in w.read()["anchors"] if "media" in k)])
    w.click("sidebar-artifacts")
    cards = lambda f: sorted(k for k in f["anchors"] if k.startswith("artifact-card-"))
    frame = soft_wait(w, lambda f: len(cards(f)) >= 3, 30)
    check("the page shows what all three threads made", frame is not None, cards(w.read()))
    shutil.rmtree(made)
    shot(w, j.out, "artifacts", settle=2)
    w.click("artifact-card-1")
    kept = soft_wait(w, lambda f: (f["state"]["files"]["opened"] or [""])[0].endswith("tides.html"), 5)
    kept = kept and kept["state"]["files"]["opened"][0]
    check("a page opens from its kept copy after its file is gone", kept and Path(kept).is_file()
          and str(made) not in kept, kept)
    w.click("artifact-card-0")
    check("the report opens from Artifacts", soft_wait(w, opened, 5) is not None, w.read()["state"]["files"])
    w.click("artifact-card-2")
    check("the picture opens in the app after its file is gone", soft_wait(
        w, lambda f: f["state"]["files"]["preview"] == "image", 10) is not None, w.read()["state"]["files"])
    shot(w, j.out, "artifact-picture")
    w.ids.key("Escape")
    soft_wait(w, lambda f: "file-viewer" not in f["anchors"], 5)
    w.click("artifact-thread-1")
    check("a card leads to its thread", soft_wait(w, lambda f: f["state"]["session"] == threads[1]
                                                  and "page" not in f["anchors"]) is not None,
          [w.read()["state"]["session"], threads])
    b.set_control("model.json", {})


@step
def fleet(j, check):
    """The Fleet page: every state, pause and resume, what waits, and no page on a gateway without it."""
    real_pair_fleet.fleet(j, check, sys.modules[__name__])


@step
def agent_screen(j, check):
    """The agent's browser in the screen view. Needs x11vnc on PATH (REAL_PAIR_TOOLS)."""
    real_pair_agent_screen.agent_screen(j, check, sys.modules[__name__])


def main(binary, out):
    from parity_driver import X11
    assert Path(os.environ["XDG_RUNTIME_DIR"]).is_relative_to(out)
    assert os.environ.get("DISPLAY") and os.environ.get("GAMESCOPE_WAYLAND_DISPLAY")
    tree = Path(os.environ["REAL_PAIR_TREE"])
    private = out / "private"
    private.mkdir(mode=0o700, exist_ok=True)
    os.environ.update(WAYLAND_DISPLAY=os.environ["GAMESCOPE_WAYLAND_DISPLAY"],
                      PARITY_CONTENT=str(tree / "apps/desktop-gpui/tests/fixtures/parity/content.json"))
    backend = Backend(out)
    started = time.monotonic()
    x11 = None
    journey = None
    try:
        backend.start()
        print(f"STEP gateway ready in {time.monotonic() - started:.1f}s", flush=True)
        x11 = X11()
        runner = SimpleNamespace(binary=binary, extra=["--python", str(SCRIPTS / "real_pair_bridge.py")], x11=x11,
                                 private=private, contract={"viewports": VIEWPORTS},
                                 compositor=[sys.executable, __file__, "--capture", str(out), str(out / "frame.png")],
                                 content=json.loads((tree / "apps/desktop-gpui/tests/fixtures/parity/content.json").read_text()))
        journey = Journey(runner, backend, out)
        journey.window = journey.launch()
        only = [s for s in os.environ.get("REAL_PAIR_STEPS", "").split(",") if s]
        for name, function in STEPS.items():
            if only and name not in only:
                continue
            began = time.monotonic()
            check = Check(name)
            try:
                if journey.window.proc.poll() is not None:
                    journey.window = journey.launch()
                function(journey, check)
            except Exception as exc:  # health: allow BLE001 -- the journey's step boundary: any failure is a failed check, its traceback goes to fail-<step>.txt, and the next step runs
                check(f"step completed without an error ({type(exc).__name__})", False,
                      "".join(traceback.format_exception_only(exc)).strip())
                (out / f"fail-{name}.txt").write_text(traceback.format_exc())
                try:
                    shot(journey.window, out, f"fail-{name}", settle=0.1)
                    close_overlay(journey.window)
                except (RuntimeError, AssertionError, OSError, subprocess.SubprocessError) as shot_error:
                    print(f"STEP {name}: no failure screenshot ({shot_error})", file=sys.stderr, flush=True)
            print(f"STEP {name}: {time.monotonic() - began:.1f}s", flush=True)
    finally:
        if journey and journey.window:
            journey.window.stop()
        backend.stop()
        if x11:
            x11.close()
        (out / "results.json").write_text(json.dumps(RESULTS, indent=1))
        (out / "chats.json").write_text(json.dumps(journey.chats if journey else {}, indent=1))
    failed = [r for r in RESULTS if not r["ok"]]
    print(f"SUMMARY {len(RESULTS) - len(failed)} passed, {len(failed)} failed", flush=True)
    return 1 if failed or not RESULTS else 0


if __name__ == "__main__":
    if sys.argv[1] == "--capture":
        capture(*map(Path, sys.argv[2:]))
    else:
        sys.exit(main(Path(sys.argv[1]), Path(sys.argv[2])))
