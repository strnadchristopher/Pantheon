#!/usr/bin/env python3
"""Compare whole desktop apps from the outside: start time, memory and idle CPU on one gateway.

Started by ``run-desktop-compare`` in the sealed namespace and headless Gamescope display the other GPUI
benches use. One gateway (from the release's own source tree, with fake models) serves an isolated home
with 60 short chats, and each app attaches to it the way an installed copy does. Neither app needs any
instrumentation, so packaged releases can be compared:

- ``window_s``   launch to a viewable window.
- ``settled_s``  launch to the first capture that already looks like the app at rest (99% of pixels), so
                 a splash screen or a skeleton does not count as started. Resolution is ``capture_gap_s``.
- ``pss_mb``     proportional set size of every process the app started, after ``IDLE`` seconds at rest.
                 Shared pages are split between their users. The gateway is not included for either app.
- ``vram_mb``    video memory the same processes hold, from the DRM fdinfo of the graphics driver.
- ``cpu_pct``    CPU time of those processes over ``SAMPLE`` idle seconds, as a share of one core.

Each app gets one unmeasured launch first (first-run setup and welcome panel, disk cache); measured runs
are then interleaved. Look at the saved ``LABEL-N.png`` captures before trusting a report.
Usage: desktop_compare.py OUT LABEL=KIND:EXECUTABLE ...   KIND is gpui or electron.
"""
from __future__ import annotations

import io
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import time
import uuid
from pathlib import Path

import numpy
from PIL import Image

SCRIPTS = Path(__file__).resolve().parent
TREE = Path(os.environ["REAL_PAIR_TREE"])  # health: allow HX005 -- a one-shot script; run-desktop-compare sets it for this process
sys.path.insert(0, str(TREE / "apps/desktop-gpui/scripts"))  # the gateway fixture that matches the release
from parity_driver import X11, command
import real_pair_acceptance
from real_pair_acceptance import Backend, Gateway

VIEWPORT = (1280, 860)
CHATS = 60
WATCH, IDLE, SAMPLE = 25.0, 15.0, 30.0
CLOCK = os.sysconf("SC_CLK_TCK")
# A process each app only keeps while it runs normally, so an error screen is never measured.
CONNECTED = {"gpui": r"^python", "electron": r" renderer "}


def tree_of(root: int) -> list[int]:
    """Every live process the app started. Helpers that detach are found by the app's launch marker."""
    marker = f"DESKTOP_COMPARE_ROOT={root_marker(root)}".encode()
    found = []
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                if marker in (entry / "environ").read_bytes().split(b"\0"):
                    found.append(int(entry.name))
            except OSError:
                continue
    parents = {}
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                parents[int(entry.name)] = int((entry / "stat").read_text().rsplit(") ", 1)[1].split()[1])
            except (OSError, IndexError):
                continue
    seen = set(found) | {root}
    while more := {pid for pid, parent in parents.items() if parent in seen} - seen:
        seen |= more
    return sorted(seen & parents.keys())


MARKERS: dict[int, str] = {}


def root_marker(pid: int) -> str:
    return MARKERS[pid]


def pss_kb(pid: int) -> int:
    match = re.search(r"^Pss:\s+(\d+)", Path(f"/proc/{pid}/smaps_rollup").read_text(encoding="utf-8"), re.MULTILINE)
    return int(match[1]) if match else 0


def vram_kb(pids: list[int]) -> int:
    clients = {}
    for pid in pids:
        for info in Path(f"/proc/{pid}/fdinfo").glob("*"):
            try:
                text = info.read_text()
            except OSError:
                continue
            client = re.search(r"^drm-client-id:\s+(\d+)", text, re.MULTILINE)
            memory = re.search(r"^drm-(?:resident|memory)-vram:\s+(\d+) KiB", text, re.MULTILINE)
            if client and memory:
                clients[client[1]] = int(memory[1])
    return sum(clients.values())


def ticks(pids: list[int]) -> dict[int, int]:
    out = {}
    for pid in pids:
        try:
            fields = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8").rsplit(") ", 1)[1].split()
        except OSError:
            continue
        out[pid] = int(fields[11]) + int(fields[12])
    return out


def name_of(pid: int) -> str:
    argv = Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace").strip()
    kind = re.search(r"--type=([\w-]+)", argv)
    return f"{Path(argv.split(' ')[0]).name}{' ' + kind[1] if kind else ''}"


def find_window(pids: list[int]) -> str | None:
    """The app's largest viewable X11 window."""
    best = (0, None)
    for line in command("xwininfo", "-root", "-tree").splitlines():
        match = re.match(r"\s+(0x[\da-f]+) .*?(\d+)x(\d+)\+", line)
        if not match or int(match[2]) * int(match[3]) <= max(best[0], 90_000):
            continue
        owner = re.search(r"=\s*(\d+)", command("xprop", "-id", match[1], "_NET_WM_PID"))
        if owner and int(owner[1]) in pids and "IsViewable" in command("xwininfo", "-id", match[1]):
            best = (int(match[2]) * int(match[3]), match[1])
    return best[1]


def screen(out: Path) -> bytes:
    return subprocess.check_output([sys.executable, str(TREE / "apps/desktop-gpui/scripts/real_pair_acceptance.py"),
                                    "--capture", str(out), str(out / "frame.png")], timeout=15)


def pixels(data: bytes) -> numpy.ndarray:
    return numpy.asarray(Image.open(io.BytesIO(data)).convert("RGB"), dtype=numpy.int16)


def argv_env(kind: str, executable: Path, state: Path) -> tuple[list[str], dict]:
    python = os.environ["REAL_PAIR_PYTHON"]
    # SSH_*: Electron turns its GPU off in an SSH session, which would measure a slower app than users run.
    env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY" and not k.startswith("SSH_")}
    env.update(LC_ALL="C.UTF-8", PYTHONPATH=str(TREE), XDG_SESSION_TYPE="x11", SHELL="/bin/bash",
               HERMES_DISABLE_LAZY_INSTALLS="1")  # offline: nothing waits for a plugin download that cannot come
    if kind == "electron":
        env.update(HERMES_DESKTOP_HERMES_ROOT=str(TREE), HERMES_DESKTOP_PYTHON=python,
                   HERMES_DESKTOP_USER_DATA_DIR=str(state), HERMES_DESKTOP_SKIP_QUIT_CONFIRM="1")
        return [str(executable), "--ozone-platform=x11"], env
    return [str(executable), "--state-dir", str(state), "--python",
            str(TREE / "apps/desktop-gpui/scripts/real_pair_bridge.py")], env  # execs the client's own bridge


def stop(proc, pids) -> None:
    for number in (signal.SIGTERM, signal.SIGKILL):
        for pid in pids:
            try:
                os.kill(pid, number)
            except ProcessLookupError:
                continue
        time.sleep(2)
    proc.wait(timeout=10)


def run(out: Path, label: str, kind: str, executable: Path, name: str, x11, warmup=False) -> dict:
    state = out / "state-of" / label
    state.mkdir(parents=True, exist_ok=True, mode=0o700)
    argv, env = argv_env(kind, executable, state)
    marker = uuid.uuid4().hex
    env["DESKTOP_COMPARE_ROOT"] = marker
    load = os.getloadavg()[0]
    with open(out / f"{name}.log", "wb") as log:
        start = time.monotonic()
        proc = subprocess.Popen(argv, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
    MARKERS[proc.pid] = marker
    pids = [proc.pid]
    try:
        window = None
        while window is None:
            if proc.poll() is not None or time.monotonic() - start > 60:
                raise RuntimeError(f"{name}: no window (exit {proc.poll()}); see {name}.log")
            window = find_window(tree_of(proc.pid))
        window_s = time.monotonic() - start
        x11.resize(int(window, 16), *VIEWPORT)
        frames = []
        while time.monotonic() - start < WATCH:
            frames.append((time.monotonic() - start, screen(out)))
        if warmup:  # dismiss a first-run welcome panel, so the measured launches open on the main view
            x11.lib.XSetInputFocus(x11.display, int(window, 16), 2, 0)
            code = x11.lib.XKeysymToKeycode(x11.display, x11.lib.XStringToKeysym(b"Escape"))
            for down in (1, 0):
                x11.xtest.XTestFakeKeyEvent(x11.display, code, down, 0)
                x11.lib.XSync(x11.display, 0)
                time.sleep(0.1)
        time.sleep(IDLE)
        pids = tree_of(proc.pid)
        memory = {}
        for pid in pids:
            try:
                memory[f"{name_of(pid)} ({pid})"] = round(pss_kb(pid) / 1024, 1)
            except OSError:
                continue
        if not any(re.search(CONNECTED[kind], process) for process in memory):
            (out / f"{name}-broken.png").write_bytes(screen(out))
            raise RuntimeError(f"{name}: not connected, only {list(memory)}")
        before, began = ticks(pids), time.monotonic()
        time.sleep(SAMPLE)
        after, elapsed = ticks(pids), time.monotonic() - began
        cpu = sum(after[pid] - before[pid] for pid in before if pid in after) / CLOCK / elapsed
        rest = screen(out)
        (out / f"{name}.png").write_bytes(rest)
        final = pixels(rest)
        settled = None
        for at, data in reversed(frames):  # the start of the last unbroken run of at-rest captures
            same = (numpy.abs(pixels(data) - final).max(axis=2) <= 12).mean()
            if same < 0.99:
                break
            settled = at
        times = [at for at, _ in frames]
        return {"window_s": round(window_s, 2), "settled_s": settled and round(settled, 2),
                "capture_gap_s": round((times[-1] - times[0]) / max(1, len(times) - 1), 2),
                "pss_mb": round(sum(memory.values()), 1), "vram_mb": round(vram_kb(pids) / 1024, 1),
                "cpu_pct": round(100 * cpu, 2), "processes": memory, "load": round(load, 1)}
    finally:
        stop(proc, tree_of(proc.pid) if proc.poll() is None else pids)


def full_gateway(out: Path) -> None:
    """The fixture starts a sessions-only gateway, which the Electron app rightly replaces with its own full
    one. Start a full gateway instead, so both apps attach to the same process. Its model is a plain custom
    endpoint: the Electron app rejects the fixture's fake subscription and would sit on its setup screen."""
    fixture = out / "fixture"
    shutil.copytree(TREE / "apps/desktop-gpui/scripts", fixture)
    source = (fixture / "real_pair_backend.py").read_text()
    for old, new in (("sessions_only=True", "sessions_only=False"),
                     ('"model": {"default": "claude-opus-5-5", "provider": "claude-max"}',
                      '"model": {"default": "bench-model", "provider": "custom", "api_key": "bench",'
                      ' "base_url": f"http://127.0.0.1:{port}/v1"}')):
        if source.count(old) != 1:
            raise RuntimeError(f"real_pair_backend.py changed: expected one {old!r}")
        source = source.replace(old, new)
    (fixture / "real_pair_backend.py").write_text(source)
    real_pair_acceptance.SCRIPTS = fixture


def seed(backend) -> None:
    gateway = Gateway()
    spec, now = [], time.time()
    try:
        gateway.call("model.options", explicit_only=True, refresh=True)
        for i in range(CHATS):
            snap = gateway.call("session.create", source="gui", request_id=str(uuid.uuid4()), title=f"Background chat {i:02d}")
            gateway.call("session.detach", session_id=snap["session_id"], subscription_id=snap["subscription_id"])
            spec.append([snap["stored_session_id"], 2 + i % 5, now - 86400 * 3 + i * 60])
    finally:
        gateway.close()
    backend.stop()
    (backend.out / "seed.json").write_text(json.dumps(spec))
    subprocess.run([os.environ["REAL_PAIR_PYTHON"], "-B", str(SCRIPTS / "kpi_seed.py"), os.environ["HERMES_HOME"],
                    str(backend.out / "seed.json")], check=True, cwd=TREE, env={**os.environ, "PYTHONPATH": str(TREE)},
                   timeout=600)
    backend.start()


def main(out: Path, apps: dict[str, tuple[str, Path]]) -> int:
    os.environ["WAYLAND_DISPLAY"] = os.environ["GAMESCOPE_WAYLAND_DISPLAY"]
    backend, x11 = Backend(out), X11()
    report: dict = {"tree": str(TREE), "viewport": VIEWPORT, "chats": CHATS, "runs": {label: [] for label in apps}}
    try:
        full_gateway(out)
        backend.start()
        seed(backend)
        for label, (kind, executable) in apps.items():
            warm = run(out, label, kind, executable, f"{label}-warmup", x11, warmup=True)
            if backend.proc.poll() is not None:
                raise RuntimeError(f"{label} replaced the shared gateway; its numbers would include one")
            print(f"STEP warmup {label}: {json.dumps(warm)}", flush=True)
        for index in range(int(os.environ.get("COMPARE_RUNS", "5"))):
            for label in list(apps)[:: 1 if index % 2 == 0 else -1]:
                result = run(out, label, *apps[label], f"{label}-{index}", x11)
                if backend.proc.poll() is not None:
                    raise RuntimeError(f"{label} replaced the shared gateway; its numbers would include one")
                report["runs"][label].append(result)
                (out / "desktop-compare.json").write_text(json.dumps(report, indent=1))
                print(f"RUN {index} {label}: {json.dumps(result)}", flush=True)
    finally:
        backend.stop()
        x11.close()
    report["median"] = {label: {key: round(statistics.median(values), 2) for key in
                                ("window_s", "settled_s", "capture_gap_s", "pss_mb", "vram_mb", "cpu_pct")
                                if (values := [r[key] for r in runs if r[key] is not None])}
                        for label, runs in report["runs"].items()}
    (out / "desktop-compare.json").write_text(json.dumps(report, indent=1))
    print("SUMMARY " + json.dumps(report["median"]), flush=True)
    return 0


if __name__ == "__main__":
    chosen = {}
    for pair in sys.argv[2:]:
        tag, spec = pair.split("=", 1)
        chosen[tag] = (spec.split(":", 1)[0], Path(spec.split(":", 1)[1]))
    sys.exit(main(Path(sys.argv[1]), chosen))
