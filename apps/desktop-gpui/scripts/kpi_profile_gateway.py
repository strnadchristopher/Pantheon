#!/usr/bin/env python3
"""Profile the gateway's ``session.resume`` with py-spy on a seeded KPI home (a profiling aid).

Usage (inside a loopback-only namespace, see ``run-kpi-bench``):
    kpi_profile_gateway.py SEEDED_KPI_ARTIFACT_DIR OUT TREE PY_SPY [LABEL] [CALLS]

Copies the artifact's isolated home into OUT, starts ``real_pair_backend.py`` from TREE under
``py-spy record --format raw`` (collapsed stacks, all threads), times CALLS resumes of the LABEL
session (default ``xlarge``, 15 calls) through the production bridge, and writes ``prof.txt`` (the
stacks) and ``top.txt`` (self and inclusive time per function, gateway threads only).
"""
import collections
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))


IDLE = ("Condition.wait", "_worker (concurrent", "_park", "select (selectors", "Thread._wait_for_tstate_lock",
        "dequeue", "_loop (tui_gateway", "_start_workers", "Event.wait", "sleep")


def summarize(raw: Path, top: Path) -> None:
    """Self and inclusive share of the non-idle samples (a leaf in IDLE is a parked thread)."""
    self_t, incl = collections.Counter(), collections.Counter()
    total = 0
    for line in raw.read_text(encoding="utf-8").splitlines():
        stack, _, count = line.rpartition(" ")
        if not stack:
            continue
        n = int(count)
        frames = stack.split(";")
        if any(idle in frames[-1] for idle in IDLE):
            continue
        total += n
        self_t[frames[-1]] += n
        for frame in set(frames):
            incl[frame] += n
    with top.open("w", encoding="utf-8") as out:
        out.write(f"samples {total}\n\n== self ==\n")
        for frame, n in self_t.most_common(60):
            out.write(f"{n / total * 100:6.1f}% {frame}\n")
        out.write("\n== inclusive ==\n")
        for frame, n in incl.most_common(150):
            out.write(f"{n / total * 100:6.1f}% {frame}\n")


def main(seeded: Path, out: Path, tree: Path, py_spy: str, label="xlarge", calls=15) -> None:
    report = json.loads((seeded / "kpi-report.json").read_text())
    sid = report["sids"][label]
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    shutil.copytree(seeded / "home", out / "home", symlinks=True,
                    ignore=shutil.ignore_patterns("gateway.sock", "*.pid", "*.lock"))
    os.environ.update(HOME=str(out / "home"), HERMES_HOME=str(out / "home/hermes"), REAL_PAIR_TREE=str(tree),
                      PYTHONDONTWRITEBYTECODE="1")
    bridge = out / "bridge.py"
    s = tree / "apps/desktop-gpui/scripts"
    bridge.write_text("\n".join((s / n).read_text() for n in ("plugin_routes.py", "workflow_routes.py", "gateway_bridge.py")))
    os.environ["REAL_PAIR_BRIDGE"] = str(bridge)
    env = {**os.environ, "PYTHONPATH": str(tree)}
    raw = out / "prof.txt"
    proc = subprocess.Popen([py_spy, "record", "--format", "raw", "--rate", "500", "--nonblocking", "--threads", "--output", str(raw),
                             "--", os.environ["REAL_PAIR_PYTHON"], "-B", str(SCRIPTS / "real_pair_backend.py"), str(out)],
                            cwd=tree, env=env, stdout=open(out / "backend.log", "wb"), stderr=subprocess.STDOUT,
                            start_new_session=True)
    from real_pair_acceptance import Gateway
    deadline = time.monotonic() + 120
    while True:
        try:
            gw = Gateway()
            break
        except Exception:  # health: allow BLE001 -- the gateway is still booting
            if time.monotonic() > deadline or proc.poll() is not None:
                raise
            time.sleep(1)
    gw.close()
    from kpi_bench import settle
    settle(Gateway)  # profile the resume path, not the gateway's own start-up
    gw = Gateway()
    times = []
    try:
        for _ in range(calls):
            t0 = time.perf_counter()
            snap = gw.call("session.resume", session_id=sid, display_projection=True)
            times.append(round((time.perf_counter() - t0) * 1000, 1))
            gw.call("session.detach", session_id=snap["session_id"], subscription_id=snap["subscription_id"])
    finally:
        gw.close()
        children = subprocess.run(["pgrep", "-P", str(proc.pid)], capture_output=True, text=True, check=False,
                                  timeout=10).stdout.split()
        for child in children:
            os.kill(int(child), signal.SIGTERM)
        try:
            proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
    print("resume ms:", times)
    (out / "times.json").write_text(json.dumps(times))
    summarize(raw, out / "top.txt")


if __name__ == "__main__":
    a = sys.argv[1:]
    main(Path(a[0]), Path(a[1]), Path(a[2]), a[3], *(a[4:5] or []), *(map(int, a[5:6]) or []))
