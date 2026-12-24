#!/usr/bin/env python3
"""GPUI responsiveness KPIs: the release client(s) against the real gateway, measured from its own marks.

Started by ``run-kpi-bench`` inside the same sealed namespace and headless Gamescope display as
``run-real-pair``. One gateway from this tree serves an isolated home seeded with a fixed fixture
(60 short chats plus 24 / 200 / 600 / 2000-message transcripts of markdown, tables, fenced code and
tool calls). Every client is launched in its production attach mode (no fixture, no probe) with
``PANTHEON_KPI_LOG=1``, so stderr carries ``kpi`` marks (``src/kpi.rs``): when each frame's render
began, its main-thread CPU time, and when a painted frame first showed a new state (active session,
message count, overlay, sidebar, draft length...). A KPI is the wall-clock time from injecting an
XTest input to the end of the first painted frame that shows its result.

Where to click comes from one calibration pass: the first client, in fixture mode over the real
bridge with the test probe, walks the same journey and records each target's rectangle. The
measured clients replay those points; every step checks the mark names the expected session, so a
layout difference fails loudly instead of measuring the wrong thing.

Runs: each binary runs ``KPI_RUNS`` times (default 3), interleaved A B A B ..., each run against a
freshly restarted gateway (cold gateway caches, warm OS cache) once it has settled (``settle``). Results: ``kpi-report.json`` (every
sample) and ``kpi-summary.json`` (medians across runs) in the artifact directory.

Each label's runs use the gateway and embedded bridge of that label's source tree (both sides of the
wire change between a before and an after); seeding and calibration use the first label's.

With ``KPI_SHOTS=1``, each label then captures the main surfaces at the same states (``shots/LABEL``) and
every capture is compared with the first label's (``shots_diff``: differing pixels, plus diff images).

Usage: kpi_bench.py OUT LABEL=BINARY:TREE [LABEL=BINARY:TREE ...]  (``run-kpi-bench`` builds the
bridges as ``OUT/bridge-LABEL.py``)
"""
from __future__ import annotations

import itertools
import json
import os
import re
import signal
import statistics
import subprocess
import sys
import time
import uuid
from pathlib import Path
from types import SimpleNamespace

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))

VIEWPORT = [1280, 860]
# label -> (title, message count). Big enough that resume, parse and layout costs show.
SESSIONS = {
    "small": ("KPI small chat", 24),
    "medium": ("KPI medium chat", 200),
    "large": ("KPI large chat", 600),
    "xlarge": ("KPI very large chat", 2000),
}
BACKGROUND = 60
ORACLE = 4000  # messages in Oracle, the chat every client opens on
OPEN_ORDER = ["small", "medium", "large", "xlarge"]
TYPED = "measure typing latency here"


# ── marks ───────────────────────────────────────────────────────────────────────────────────


class Marks:
    """Tails one client's stderr for ``kpi`` lines."""

    PAINT = re.compile(r"(\w+)=(\S*)")

    def __init__(self, path: Path):
        self.path = path
        self.offset = 0
        self.frames: list[tuple[int, int]] = []  # (render start ns, cpu us)
        self.paints: list[tuple[int, dict]] = []
        self.other: list[tuple[str, int, str]] = []

    def poll(self):
        try:
            with self.path.open("rb") as handle:
                handle.seek(self.offset)
                data = handle.read()
        except OSError:
            return
        end = data.rfind(b"\n")
        if end < 0:
            return
        self.offset += end + 1
        for raw in data[:end].decode("utf-8", "replace").splitlines():
            if not raw.startswith("kpi "):
                continue
            parts = raw.split(" ", 3)
            if len(parts) < 3:
                continue
            name, ns = parts[1], int(parts[2])
            rest = parts[3] if len(parts) > 3 else ""
            if name == "frame":
                self.frames.append((ns, int(rest)))
            elif name == "paint":
                self.paints.append((ns, dict(self.PAINT.findall(rest))))
            else:
                self.other.append((name, ns, rest))

    def state(self) -> dict:
        self.poll()
        return self.paints[-1][1] if self.paints else {}

    def paint_after(self, t0: int, accept, timeout=30.0, what="state"):
        deadline = time.monotonic() + timeout
        while True:
            self.poll()
            for ns, state in self.paints:
                if ns >= t0 and accept(state):
                    return ns, state
            if time.monotonic() > deadline:
                last = self.paints[-1][1] if self.paints else None
                raise TimeoutError(f"no painted frame with {what} (last painted state {last})")
            time.sleep(0.002)

    def idle(self, quiet=0.4, timeout=20.0):
        """Wait until no frame has been painted for *quiet* seconds."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.poll()
            last = self.frames[-1][0] if self.frames else 0
            if time.time_ns() - last > quiet * 1e9:
                return
            time.sleep(0.05)

    def frames_between(self, t0: int, t1: int):
        self.poll()
        return [(ns, cpu) for ns, cpu in self.frames if t0 <= ns <= t1]

    def other_after(self, name: str, t0: int):
        self.poll()
        return [(ns, rest) for n, ns, rest in self.other if n == name and ns >= t0]


def ms(ns: int) -> float:
    return round(ns / 1e6, 2)


def pct(samples, p):
    if not samples:
        return None
    s = sorted(samples)
    return s[min(len(s) - 1, max(0, round((len(s) - 1) * p)))]


def dist(samples):
    if not samples:
        return {"n": 0}
    return {"n": len(samples), "p50": round(pct(samples, 0.5), 2), "p95": round(pct(samples, 0.95), 2),
            "p99": round(pct(samples, 0.99), 2), "max": round(max(samples), 2),
            "mean": round(statistics.fmean(samples), 2)}


# ── fixture ─────────────────────────────────────────────────────────────────────────────────


def seed(backend, gateway_cls, out: Path) -> dict:
    """Create the sessions through the gateway, stop it, append their transcripts, restart it."""
    gw = gateway_cls()
    made, spec = {}, []
    now = time.time()
    try:
        gw.call("model.options", explicit_only=True, refresh=True)
        for i in range(BACKGROUND):
            snap = gw.call("session.create", source="gui", request_id=str(uuid.uuid4()), title=f"Background chat {i:02d}")
            gw.call("session.detach", session_id=snap["session_id"], subscription_id=snap["subscription_id"])
            spec.append([snap["stored_session_id"], 2 + i % 5, now - 86400 * 3 + i * 60])
        for offset, (label, (title, count)) in enumerate(SESSIONS.items()):
            snap = gw.call("session.create", source="gui", request_id=str(uuid.uuid4()), title=title)
            gw.call("session.detach", session_id=snap["session_id"], subscription_id=snap["subscription_id"])
            made[label] = snap["stored_session_id"]
            # Keep all four benchmark chats solidly inside "Last 7 days" (~70h ago, far from both the 24h
            # Today/Yesterday and 48h Yesterday/Last 7 days boundaries so calibrate() and journey() always agree).
            spec.append([snap["stored_session_id"], count, now - 86400 * 3 + 3600 + offset * 600])
        snap = gw.call("session.resume", session_id="", home=True)
        gw.call("session.detach", session_id=snap["session_id"], subscription_id=snap["subscription_id"])
        made["oracle"] = snap["stored_session_id"]
        spec.append([snap["stored_session_id"], ORACLE, now - 86400 * 3])
    finally:
        gw.close()
    backend.stop()
    (out / "seed.json").write_text(json.dumps(spec))
    env = {**os.environ, "PYTHONPATH": os.environ["REAL_PAIR_TREE"]}
    with open(out / "seed.log", "w", encoding="utf-8") as log:
        subprocess.run([os.environ["REAL_PAIR_PYTHON"], "-B", str(SCRIPTS / "kpi_seed.py"), os.environ["HERMES_HOME"],
                        str(out / "seed.json")], check=True, env=env, cwd=os.environ["REAL_PAIR_TREE"],
                       stdout=log, stderr=subprocess.STDOUT, timeout=600)
    backend.start()
    return made


# ── the journey ─────────────────────────────────────────────────────────────────────────────


class Driver:
    """XTest input at fixed client coordinates."""

    def __init__(self, x11, window):
        self.x11, self.window = x11, window

    def point(self, xy):
        self.x11.move_in_client(self.window, round(xy[0]), round(xy[1]))

    def click(self, xy, dwell=0.05) -> int:
        self.point(xy)
        time.sleep(dwell)
        t0 = time.time_ns()
        self.x11.button(True)
        self.x11.button(False)
        return t0

    def key(self, name, *mods) -> int:
        t0 = time.time_ns()
        self.x11.key(name, *mods)
        return t0

    def wheel(self, xy, clicks, button, pause):
        self.point(xy)
        for _ in range(clicks):
            self.x11.xtest.XTestFakeButtonEvent(self.x11.display, button, True, 0)
            self.x11.xtest.XTestFakeButtonEvent(self.x11.display, button, False, 0)
            self.x11.lib.XFlush(self.x11.display)
            time.sleep(pause)


def center(anchor):
    from parity_driver import apply_rect
    left, top, right, bottom = apply_rect(anchor)
    return [(left + right) / 2, (top + bottom) / 2]


def calibrate(binary: Path, out: Path, x11, sids: dict) -> dict:
    """Fixture-mode client over the real bridge with the probe: where each journey target is."""
    from parity_driver import Window

    runner = SimpleNamespace(binary=binary, extra=["--python", str(SCRIPTS / "real_pair_bridge.py")], x11=x11,
                             private=out / "private", contract={"viewports": {"wide": VIEWPORT}},
                             compositor=[sys.executable, str(SCRIPTS / "real_pair_acceptance.py"), "--capture",
                                         str(out), str(out / "frame.png")],
                             content=json.loads((Path(os.environ["REAL_PAIR_TREE"]) /
                                                 "apps/desktop-gpui/tests/fixtures/parity/content.json").read_text()))
    (out / "private").mkdir(mode=0o700, exist_ok=True)
    points: dict = {}
    for attempt in range(3):  # a loaded host can miss the driver's map deadline
        private = out / "private" / f"calibrate-{attempt}"
        private.mkdir(parents=True, mode=0o700, exist_ok=True)
        try:
            window = Window(runner, private=private)
            break
        except Exception as exc:  # health: allow BLE001 -- retried, then re-raised
            print(f"STEP calibration launch {attempt} failed: {exc}", flush=True)
            if attempt == 2:
                raise
    try:
        frame = window.wait(lambda f: f["state"]["boot"] in ("ready", "welcome"), "calibration client not ready")
        if frame["state"]["boot"] == "welcome":
            window.ids.key("Escape")
        window.ready()
        window.resize("wide")
        # Production clients start on Home, which shifts the sidebar once Home resolves; wait for
        # that same post-Home layout here so calibrated row points match journey() deterministically.
        window.wait(lambda f: bool(f["state"].get("session")) and not f["state"].get("refreshing"),
                    "calibration home session did not attach")
        time.sleep(0.3)
        for label in OPEN_ORDER:
            anchor = f"stored:{sids[label]}"
            frame = window.wait(lambda f: anchor in f["anchors"], f"sidebar row for {label} not painted")
            points[f"row:{label}"] = center(frame["anchors"][anchor])
            window.click(anchor)
            window.wait(lambda f: f["state"]["session"] == sids[label] and not f["state"]["refreshing"]
                        and len(f["state"]["messages"]) > 0, f"{label} did not open")
            time.sleep(0.5)
        frame = window.read()
        for label in OPEN_ORDER:  # rows after every session is open (the switch steps click these)
            points[f"row-open:{label}"] = center(frame["anchors"][f"stored:{sids[label]}"])
        # Closing a tile reorders the list: where the very large session's row is once it is closed.
        tabs = frame["state"]["tabs"]
        window.ids.key("w", "Control_L")
        frame = window.wait(lambda f: f["state"]["tabs"] == tabs - 1, "closing the very large tile")
        time.sleep(0.5)
        frame = window.read()
        points["row-reopen:xlarge"] = center(frame["anchors"][f"stored:{sids['xlarge']}"])
        window.click(f"stored:{sids['xlarge']}")
        window.wait(lambda f: f["state"]["session"] == sids["xlarge"] and not f["state"]["refreshing"]
                    and len(f["state"]["messages"]) > 0, "xlarge did not reopen")
        time.sleep(0.5)
        frame = window.read()
        points["draft"] = center(frame["anchors"]["draft"])
        # Inside the very large transcript: its newest painted message (the active tile's thread).
        messages = [k for k in frame["anchors"] if k.startswith("transcript-message/")]
        newest = max(messages, key=lambda k: int(k.rsplit("/", 1)[1]))
        points["transcript"] = center(frame["anchors"][newest])
        points["anchors"] = sorted(frame["anchors"])
    finally:
        window.stop()
    return points


def launch(binary: Path, out: Path, name: str, x11):
    from parity_driver import eventually
    private = out / "private" / name
    private.mkdir(parents=True, mode=0o700, exist_ok=True)
    log = private / "stderr.log"
    env = {**os.environ, "LC_ALL": "C.UTF-8", "TZ": "UTC", "PANTHEON_KPI_LOG": "1"}
    env.pop("WAYLAND_DISPLAY", None)
    for key in ("PANTHEON_FRAME_LOG", "HERMES_GPUI_PARITY_FIXTURE", "REAL_PAIR_WIRE_DIR"):
        env.pop(key, None)
    if os.environ.get("KPI_WIRE"):  # every request the client sends, timed (real_pair_bridge.py)
        env["REAL_PAIR_WIRE_DIR"] = str(private)
    t_launch = time.time_ns()
    proc = subprocess.Popen([str(binary), "--state-dir", str(private / "state"),
                             "--python", str(SCRIPTS / "real_pair_bridge.py")],
                            env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                            stderr=open(log, "wb"), start_new_session=True)
    window = eventually(lambda: x11.find(proc.pid, title="Pantheon"), bool, "client window did not map", seconds=30)
    return proc, window, Marks(log), t_launch


def stop(proc):
    if proc.poll() is None:
        os.killpg(proc.pid, signal.SIGTERM)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.wait(timeout=5)


def journey(binary: Path, out: Path, name: str, x11, sids: dict, points: dict, shots: bool = False) -> dict:
    proc, window, marks, t_launch = launch(binary, out, name, x11)
    drive = Driver(x11, window)
    r: dict = {}
    try:
        def is_sid(label):
            return lambda s: s.get("sid") == sids[label]

        ns, _ = marks.paint_after(t_launch, lambda s: True, what="any paint")
        r["start_first_paint_ms"] = ms(ns - t_launch)
        ns, state = marks.paint_after(t_launch, lambda s: s.get("boot") in ("Ready", "Welcome")
                                      and int(s.get("rows", 0)) >= BACKGROUND, what="ready with rows")
        r["start_interactive_ms"] = ms(ns - t_launch)
        ns, oracle = marks.paint_after(t_launch, lambda s: is_sid("oracle")(s) and int(s["msgs"]) > 0, what="Oracle")
        sent = marks.other_after("resume_sent", t_launch)
        r["oracle_open"] = {"from_launch_ms": ms(ns - t_launch), "messages": int(oracle["msgs"]),
                            "from_request_ms": ms(ns - sent[0][0]) if sent else None}
        if state.get("boot") == "Welcome":
            drive.key("Escape")
            marks.paint_after(time.time_ns(), lambda s: s.get("boot") == "Ready", what="ready")
        x11.resize(window, *VIEWPORT)
        time.sleep(0.5)
        marks.idle(0.6)

        # Oracle, scrolled up for a while: older pages join above (none when it opened whole).
        t0 = time.time_ns()
        pages = [int(marks.state()["msgs"])]
        for _ in range(12):
            drive.wheel([VIEWPORT[0] // 2, VIEWPORT[1] // 3], 150, 4, 0.008)
            if (held := int(marks.state()["msgs"])) != pages[-1]:
                pages.append(held)
        marks.idle(0.6)
        cpu = [us / 1000 for _, us in marks.frames_between(t0, time.time_ns())]
        r["oracle_scroll_up"] = {"messages": pages, "frame_cpu_ms": dist(cpu)}

        # Cold opens: first open of each session in this client, gateway restarted before the run.
        opens = {}
        for label in OPEN_ORDER:
            t0 = drive.click(points[f"row:{label}"])
            first, _ = marks.paint_after(t0, lambda s, l=label: is_sid(l)(s) and int(s["msgs"]) > 0,
                                         what=f"{label} messages")
            done, state = marks.paint_after(t0, lambda s, l=label: is_sid(l)(s) and s["attached"] == "true"
                                            and int(s["msgs"]) > 0, what=f"{label} attached")
            sent = marks.other_after("resume_sent", t0)
            reply = marks.other_after("resume_reply", t0)
            opens[label] = {"first_paint_ms": ms(first - t0), "complete_ms": ms(done - t0), "messages": int(state["msgs"]),
                            "resume_rpc_ms": ms(reply[0][0] - sent[0][0]) if sent and reply else None}
            marks.idle(0.5)
        r["cold_open"] = opens

        # Tab switch: the sessions are open; clicking an open session's row selects its tile.
        switches = []
        for label in ["large", "xlarge", "medium", "xlarge", "large", "small", "xlarge"]:
            if marks.state().get("sid") == sids[label]:
                continue
            t0 = drive.click(points[f"row-open:{label}"])
            ns, _ = marks.paint_after(t0, lambda s, l=label: is_sid(l)(s) and int(s["msgs"]) > 0, what=f"switch {label}")
            switches.append(ms(ns - t0))
            marks.idle(0.4)
        r["tab_switch_ms"] = dist(switches)

        # Warm reopen: close the very large session's tile, open it again (gateway warm).
        if marks.state().get("sid") != sids["xlarge"]:
            t0 = drive.click(points["row-open:xlarge"])
            marks.paint_after(t0, is_sid("xlarge"), what="xlarge selected")
            marks.idle(0.4)
        t0 = drive.key("w", "Control_L")
        marks.paint_after(t0, lambda s: s.get("sid") != sids["xlarge"], what="xlarge closed")
        marks.idle(0.5)
        t0 = drive.click(points["row-reopen:xlarge"])
        first, _ = marks.paint_after(t0, lambda s: is_sid("xlarge")(s) and int(s["msgs"]) > 0, what="xlarge reopened")
        done, _ = marks.paint_after(t0, lambda s: is_sid("xlarge")(s) and s["attached"] == "true", what="xlarge reattached")
        r["warm_reopen_xlarge"] = {"first_paint_ms": ms(first - t0), "complete_ms": ms(done - t0)}
        marks.idle(0.6)

        # Scroll the very large transcript: fling up, then back down.
        t0 = time.time_ns()
        drive.wheel(points["transcript"], 150, 4, 0.008)
        drive.wheel(points["transcript"], 150, 5, 0.008)
        t1 = time.time_ns()
        marks.idle(0.4)
        frames = marks.frames_between(t0, t1 + int(3e8))
        cpu = [us / 1000 for _, us in frames]
        starts = [ns for ns, _ in frames]
        gaps = [(b - a) / 1e6 for a, b in itertools.pairwise(starts) if (b - a) < 250e6]
        r["scroll"] = {"frames": len(frames), "wheel_ms": ms(t1 - t0), "frame_cpu_ms": dist(cpu), "frame_interval_ms": dist(gaps),
                       "over_8ms": sum(c > 8.33 for c in cpu), "over_16ms": sum(c > 16.67 for c in cpu)}

        # Typing in the composer on the very large session.
        drive.click(points["draft"])
        time.sleep(0.4)
        marks.idle(0.4)
        base = int(marks.state().get("draft", 0))
        lat = []
        typing_frames = []
        for i, char in enumerate(TYPED):
            t0 = time.time_ns()
            x11.type_ascii(char)
            ns, _ = marks.paint_after(t0, lambda s, n=base + i + 1: int(s.get("draft", -1)) >= n, timeout=5,
                                      what=f"draft length {base + i + 1}")
            lat.append(ms(ns - t0))
            typing_frames += [us / 1000 for _, us in marks.frames_between(t0, ns)]
            time.sleep(0.06)
        r["typing_ms"] = dist(lat)
        r["typing_frame_cpu_ms"] = dist(typing_frames)
        x11.key("a", "Control_L")
        x11.key("BackSpace")
        marks.paint_after(time.time_ns() - int(5e8), lambda s: s.get("draft") == "0", timeout=5, what="empty draft")
        marks.idle(0.4)

        # Sidebar and the command palette popover.
        def toggle(key, mods, field, label):
            before = marks.state().get(field)
            t0 = drive.key(key, *mods)
            ns, _ = marks.paint_after(t0, lambda s: s.get(field) != before, timeout=5, what=f"{label} change")
            marks.idle(0.5)
            anim = [us / 1000 for _, us in marks.frames_between(t0, t0 + int(6e8))]
            return {"latency_ms": ms(ns - t0), "animation_frame_cpu_ms": dist(anim)}

        r["sidebar_close"] = toggle("d", ("Control_L",), "sidebar", "sidebar")
        r["sidebar_open"] = toggle("d", ("Control_L",), "sidebar", "sidebar")
        r["palette_open"] = toggle("k", ("Control_L",), "overlay", "palette")
        r["palette_close"] = toggle("Escape", (), "overlay", "palette")
        r["ok"] = True
    except Exception as exc:  # health: allow BLE001 -- one failed run is recorded and the bench moves on
        r["ok"] = False
        r["error"] = f"{type(exc).__name__}: {exc}"
        print(f"RUN {name} failed: {r['error']}", flush=True)
    finally:
        r["frames_total"] = len(marks.frames)
        stop(proc)
    return r


SHOTS = ["01-start", "02-transcript", "03-transcript-scrolled", "04-composer", "05-palette",
         "06-sidebar-closed"]


def shots(binary: Path, out: Path, label: str, x11, sids: dict, points: dict) -> list[str]:
    """The main surfaces of one client, captured from Gamescope at the same states for every label:
    the sidebar and landing, the very large transcript (markdown, tables, code) at its end and scrolled,
    a typed composer, the command palette popover and the closed sidebar."""
    directory = out / "shots" / label
    directory.mkdir(parents=True, exist_ok=True)
    proc, window, marks, t_launch = launch(binary, out, f"shots-{label}", x11)
    drive = Driver(x11, window)
    taken = []

    def shot(name, settle=1.2):
        time.sleep(settle)
        marks.idle(0.8)
        data = subprocess.check_output([sys.executable, str(SCRIPTS / "real_pair_acceptance.py"), "--capture",
                                        str(out), str(out / "frame.png")], timeout=15)
        (directory / f"{name}.png").write_bytes(data)
        taken.append(name)

    try:
        marks.paint_after(t_launch, lambda s: s.get("boot") == "Ready" and int(s.get("rows", 0)) >= BACKGROUND,
                          what="ready with rows")
        x11.resize(window, *VIEWPORT)
        drive.point([VIEWPORT[0] - 5, VIEWPORT[1] - 5])  # park the pointer where it hovers nothing
        shot("01-start")
        for label_ in OPEN_ORDER:  # the journey's order: the rows move as chats open
            t0 = drive.click(points[f"row:{label_}"])
            marks.paint_after(t0, lambda s, l=label_: s.get("sid") == sids[l] and s["attached"] == "true",
                              what=label_)
            marks.idle(0.5)
        drive.point([VIEWPORT[0] - 5, VIEWPORT[1] - 5])
        shot("02-transcript", settle=2.5)  # highlighting settles
        drive.wheel(points["transcript"], 25, 4, 0.02)
        drive.point([VIEWPORT[0] - 5, VIEWPORT[1] - 5])
        shot("03-transcript-scrolled", settle=2.5)
        drive.click(points["draft"])
        x11.type_ascii("A draft typed for the capture")
        drive.point([VIEWPORT[0] - 5, VIEWPORT[1] - 5])
        shot("04-composer")
        x11.key("a", "Control_L")
        x11.key("BackSpace")
        drive.key("k", "Control_L")
        shot("05-palette")
        drive.key("Escape")
        drive.key("d", "Control_L")
        shot("06-sidebar-closed")
    except Exception as exc:  # health: allow BLE001 -- the captures taken so far still compare
        print(f"SHOTS {label} stopped: {type(exc).__name__}: {exc}", flush=True)
    finally:
        stop(proc)
    return taken


def compare_shots(out: Path, labels: list[str]) -> dict:
    """Differing pixels (ImageMagick AE, fuzz 2%) of every capture against the first label's, and a diff image."""
    first, result = labels[0], {}
    for label in labels[1:]:
        for name in SHOTS:
            a, b = out / "shots" / first / f"{name}.png", out / "shots" / label / f"{name}.png"
            if not (a.exists() and b.exists()):
                result[f"{label}:{name}"] = None
                continue
            diff = out / "shots" / f"diff-{first}-{label}-{name}.png"
            run = subprocess.run(["magick", "compare", "-metric", "AE", "-fuzz", "2%", str(a), str(b), str(diff)],
                                 capture_output=True, text=True, timeout=60, check=False)
            try:
                result[f"{label}:{name}"] = int(float(run.stderr.split()[0]))
            except (ValueError, IndexError):
                result[f"{label}:{name}"] = run.stderr.strip()[:200]
    return result


def rpc_bench(gateway_cls, sids: dict) -> dict:
    """The gateway alone (warm, after a journey): the client's sidebar listing and session resume,
    timed through the same bridge, with reply sizes."""
    gw = gateway_cls()
    r: dict = {}
    try:
        times, size = [], 0
        for _ in range(5):
            t0 = time.perf_counter()
            page = gw.call("session.list", scope="stored", picker=True, chats_only=True, limit=80)
            times.append((time.perf_counter() - t0) * 1000)
            size = len(json.dumps(page, separators=(",", ":")).encode())
        r["session_list"] = {"ms": dist(times), "bytes": size}
        for label in OPEN_ORDER:
            times = []
            for _ in range(3):
                t0 = time.perf_counter()
                snap = gw.call("session.resume", session_id=sids[label], display_projection=True)
                times.append((time.perf_counter() - t0) * 1000)
                size = len(json.dumps(snap, separators=(",", ":")).encode())
                gw.call("session.detach", session_id=snap["session_id"], subscription_id=snap["subscription_id"])
            r[f"resume_{label}"] = {"ms": dist(times), "bytes": size}
    finally:
        gw.close()
    return r


# ── summary ─────────────────────────────────────────────────────────────────────────────────


def flatten(prefix, value, out):
    if isinstance(value, dict):
        for k, v in value.items():
            flatten(f"{prefix}.{k}" if prefix else k, v, out)
    elif isinstance(value, (int, float)) and not isinstance(value, bool):
        out[prefix] = value


def summarize(runs: dict) -> dict:
    """Median across a label's successful runs of every numeric leaf."""
    summary = {}
    for label, results in runs.items():
        leaves: dict[str, list] = {}
        for result in results:
            if not result.get("ok"):
                continue
            flat = {}
            flatten("", result, flat)
            for k, v in flat.items():
                leaves.setdefault(k, []).append(v)
        summary[label] = {k: round(statistics.median(v), 2) for k, v in sorted(leaves.items())}
        summary[label]["runs_ok"] = sum(1 for r in results if r.get("ok"))
    return summary


def settle(gateway_cls, timeout=90.0) -> float:
    """After a restart the gateway finishes its own start-up work on its loop for a few seconds (a client
    attaching then can time out). Wait until two sidebar listings in a row answer within 250 ms, so a run
    measures the client and the open path, not the gateway's boot. Returns the seconds waited."""
    began = time.monotonic()
    quick = 0
    while quick < 2 and time.monotonic() - began < timeout:
        gw = gateway_cls()
        try:
            t0 = time.monotonic()
            gw.call("session.list", scope="stored", picker=True, chats_only=True, limit=80)
            quick = quick + 1 if time.monotonic() - t0 < 0.25 else 0
        finally:
            gw.close()
        time.sleep(0.5)
    return round(time.monotonic() - began, 1)


def use_tree(out: Path, label: str, tree: Path) -> None:
    """The gateway (re)started next, and the clients launched next, run *label*'s source tree."""
    os.environ["REAL_PAIR_TREE"] = str(tree)
    os.environ["REAL_PAIR_BRIDGE"] = str(out / f"bridge-{label}.py")
    # KPI_NOCOMP_LABELS: these labels' gateway refuses wire compression (real_pair_backend's knob).
    if label in os.environ.get("KPI_NOCOMP_LABELS", "").split(","):
        os.environ["REAL_PAIR_WS_WIRE_COMPRESSION"] = "0"
    else:
        os.environ.pop("REAL_PAIR_WS_WIRE_COMPRESSION", None)


def main(out: Path, binaries: dict, trees: dict) -> int:
    from parity_driver import X11
    from real_pair_acceptance import Backend, Gateway

    os.environ.update(WAYLAND_DISPLAY=os.environ["GAMESCOPE_WAYLAND_DISPLAY"],
                      PARITY_CONTENT=str(Path(os.environ["REAL_PAIR_TREE"]) / "apps/desktop-gpui/tests/fixtures/parity/content.json"))
    runs_per = int(os.environ.get("KPI_RUNS", "3"))
    backend = Backend(out)
    x11 = X11()
    report: dict = {"binaries": {k: str(v) for k, v in binaries.items()}, "viewport": VIEWPORT,
                    "sessions": SESSIONS, "runs": {k: [] for k in binaries}}
    first = next(iter(binaries))
    report["trees"] = {k: str(v) for k, v in trees.items()}
    try:
        use_tree(out, first, trees[first])
        backend.start()
        sids = seed(backend, Gateway, out)
        report["sids"] = sids
        print(f"STEP seeded {sids}", flush=True)
        os.environ["PARITY_HOME_ONLY"] = "1"
        try:
            points = calibrate(next(iter(binaries.values())), out, x11, sids)
        finally:
            os.environ.pop("PARITY_HOME_ONLY", None)
        report["points"] = points
        (out / "calibration.json").write_text(json.dumps(points, indent=1))
        print("STEP calibrated", flush=True)
        labels = list(binaries)
        for run in range(runs_per):
            order = labels if run % 2 == 0 else labels[::-1]
            for label in order:
                backend.stop()
                use_tree(out, label, trees[label])
                backend.start()
                settled = settle(Gateway)
                began = time.monotonic()
                load = os.getloadavg()[0]
                result = journey(binaries[label], out, f"{label}-{run}", x11, sids, points)
                result["load_before"], result["load_after"] = round(load, 1), round(os.getloadavg()[0], 1)
                result["gateway_settle_s"] = settled
                try:
                    result["gateway"] = rpc_bench(Gateway, sids)
                except Exception as exc:  # health: allow BLE001 -- the client numbers stand without it
                    result["gateway_error"] = f"{type(exc).__name__}: {exc}"
                report["runs"][label].append(result)
                print(f"STEP run {run} {label}: ok={result.get('ok')} in {time.monotonic() - began:.0f}s", flush=True)
                (out / "kpi-report.json").write_text(json.dumps(report, indent=1))
        if os.environ.get("KPI_SHOTS"):
            for label in labels:
                backend.stop()
                use_tree(out, label, trees[label])
                backend.start()
                settle(Gateway)
                report.setdefault("shots", {})[label] = shots(binaries[label], out, label, x11, sids, points)
            report["shots_diff"] = compare_shots(out, labels)
            print("SHOTS " + json.dumps(report["shots_diff"]), flush=True)
    finally:
        backend.stop()
        x11.close()
        report["summary"] = summarize(report["runs"])
        (out / "kpi-report.json").write_text(json.dumps(report, indent=1))
        (out / "kpi-summary.json").write_text(json.dumps(report["summary"], indent=1))
    print("SUMMARY " + json.dumps(report["summary"]), flush=True)
    return 0 if all(r.get("ok") for runs in report["runs"].values() for r in runs) else 1


if __name__ == "__main__":
    target = Path(sys.argv[1])
    pairs = dict(arg.split("=", 1) for arg in sys.argv[2:])
    sys.exit(main(target, {k: Path(v.split(":", 1)[0]).resolve() for k, v in pairs.items()},
                  {k: Path(v.split(":", 1)[1]).resolve() for k, v in pairs.items()}))
