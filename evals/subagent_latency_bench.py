#!/usr/bin/env python3
"""How responsive the main agent stays while its subagents work.

    python evals/subagent_latency_bench.py --tree TREE --python VENV_PYTHON --out DIR [--levels 0,2,4,8]

One isolated gateway from TREE (its own home under DIR, never a real one) and a stub model in a process
of its own, so the model costs the gateway no GIL time and nothing is spent. A client attaches the way the
GPUI app does (its embedded bridge, ``--attach``). For each level one chat delegates that many subagents,
which stream text and run real ``terminal`` / ``read_file`` / ``search_files`` / ``write_file`` calls until
the level ends; meanwhile a second chat is measured:

- ``ttft_ms``: ``prompt.submit`` written to the first ``message.delta`` read, by the client
- ``ack_ms``: the ``prompt.submit`` reply (the sent message is accepted)
- ``typing_ms``: ``complete.slash`` round trip, the one call typing in the composer makes. The text itself
  is drawn by the app without the gateway, so this is the gateway's whole share of typing latency
- ``delta_lag_ms``: a streamed piece leaving the stub model to the client reading it
- ``loop_lag_ms``: how late a 20 ms timer fires on the gateway's event loop
- ``ws_write_ms``: time the gateway takes to get a batch of frames onto a client's socket (``WSTransport``)

Each report carries the host's load before and after every level: on a busy host read p50 first, and
compare runs made under similar load. ``--compare before.json after.json`` prints both.

``--separate`` runs the subagents under a second gateway process on the same host while the first is measured:
what moving their loops out of the main process can win at best, with the host's CPU still shared.
"""
from __future__ import annotations

import argparse
import asyncio
import json
import os
import queue
import signal
import statistics
import subprocess
import sys
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

METRICS = ("ttft_ms", "ack_ms", "typing_ms", "delta_lag_ms", "loop_lag_ms", "ws_write_ms")
WORDS = "the subagent reads another file and explains what it found before it goes on ".split()


# ── the stub model (its own process) ────────────────────────────────────────────────────────


def _text(content) -> str:
    if isinstance(content, list):
        return "".join(part.get("text", "") for part in content if isinstance(part, dict))
    return content if isinstance(content, str) else ""


def _work_call(step: int, name: str) -> tuple[str, dict]:
    """The subagent's next real tool call: a rotation of what coding subagents do most."""
    return [
        ("terminal", {"command": "git log --stat -n 40 | head -c 20000"}),
        ("read_file", {"path": "run_agent.py", "offset": 1 + 200 * (step % 5), "limit": 400}),
        ("search_files", {"pattern": "def _load_config", "path": "agent"}),
        ("write_file", {"path": f"{os.environ['BENCH_WORK']}/{name}-{step}-{time.time_ns()}.txt", "content": "line\n" * 400}),
    ][step % 4]


class Stub(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):
        pass

    def do_GET(self):
        self._json({"object": "list", "data": [{"id": "stub", "object": "model"}]})

    def _json(self, body):
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        messages = body.get("messages") or []
        users = [_text(m.get("content")) for m in messages if m.get("role") == "user"]
        last = users[-1] if users else ""
        if not body.get("stream"):  # titles and other side calls
            return self._json({"id": "s", "object": "chat.completion", "created": 0, "model": "stub",
                               "choices": [{"index": 0, "finish_reason": "stop",
                                            "message": {"role": "assistant", "content": '{"title": "Bench"}'}}],
                               "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        steps = 0
        for message in reversed(messages):
            if message.get("role") == "user":
                break
            steps += message.get("role") == "tool"
        try:
            if "BENCH-PING" in last:
                for _ in range(30):  # each piece says when it left
                    self._chunk({"content": f"[{time.time_ns()}] "})
                    time.sleep(0.02)
                return self._end("stop")
            if "BENCH-LOAD" in last and not steps:
                _, count, until = last[last.index("BENCH-LOAD"):].split()[:3]
                tasks = [{"goal": f"BENCH-WORK w{i} {until}"} for i in range(int(count))]
                return self._call("delegate_task", {"tasks": tasks}, steps)
            if "BENCH-WORK" in last:
                _, name, until = last[last.index("BENCH-WORK"):].split()[:3]
                for i in range(80):  # about 100 tokens a second, as a fast model streams
                    self._chunk({"content": WORDS[i % len(WORDS)] + " "})
                    time.sleep(0.01)
                if time.time() < float(until):
                    return self._call(*_work_call(steps, name), steps)
            self._chunk({"content": "Done."})
            self._end("stop")
        except OSError:
            pass

    def _chunk(self, delta, finish=None):
        frame = {"id": "s", "object": "chat.completion.chunk", "created": 0, "model": "stub",
                 "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
        self.wfile.write(f"data: {json.dumps(frame)}\n\n".encode())
        self.wfile.flush()

    def _call(self, name, arguments, index):
        self._chunk({"tool_calls": [{"index": 0, "id": f"c{time.time_ns()}-{index}", "type": "function",
                                     "function": {"name": name, "arguments": json.dumps(arguments)}}]})
        self._end("tool_calls")

    def _end(self, reason):
        self._chunk({}, reason)
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


def stub_main(port_file: str) -> None:
    class Server(ThreadingHTTPServer):
        request_queue_size = 128
        daemon_threads = True
    server = Server(("127.0.0.1", 0), Stub)
    Path(port_file).write_text(str(server.server_address[1]), encoding="utf-8")
    server.serve_forever()


# ── the gateway, with two passive probes ────────────────────────────────────────────────────


def gateway_main(out: str) -> int:
    from gateway.run import start_gateway
    from tui_gateway.ws import WSTransport

    # One line a sample, line-buffered: a probe must not hold the loop on a big flush.
    log = open(Path(out) / "probe.jsonl", "a", buffering=1, encoding="utf-8")
    send = WSTransport._safe_send_many

    async def timed(self, *args, **kwargs):
        began = time.perf_counter()
        try:
            return await send(self, *args, **kwargs)
        finally:
            log.write(json.dumps(["ws_write_ms", time.time(), (time.perf_counter() - began) * 1000]) + "\n")

    WSTransport._safe_send_many = timed

    async def lag():
        while True:
            began = time.perf_counter()
            await asyncio.sleep(0.02)
            log.write(json.dumps(["loop_lag_ms", time.time(), (time.perf_counter() - began - 0.02) * 1000]) + "\n")

    async def run():
        probe = asyncio.create_task(lag())
        try:
            return await start_gateway(replace=False, verbosity=1, sessions_only=True)
        finally:
            probe.cancel()

    return 0 if asyncio.run(run()) else 1


# ── the client ──────────────────────────────────────────────────────────────────────────────


class Client:
    """The app's bridge, attached to the gateway; every frame is stamped when it is read."""

    def __init__(self, python: str, bridge: Path, env: dict):
        self.proc = subprocess.Popen([python, "-B", "-u", str(bridge), "--attach"], env=env,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        assert self.proc.stdin is not None and self.proc.stdout is not None
        self.stdin, self.stdout = self.proc.stdin, self.proc.stdout
        self.replies: dict[int, queue.Queue] = {}
        self.events: queue.Queue = queue.Queue()
        self.hello: queue.Queue = queue.Queue()
        self.lock, self.next = threading.Lock(), 0
        threading.Thread(target=self._read, daemon=True).start()
        first = self.hello.get(timeout=60)
        if first.get("bridge") != "connected":
            self.close()
            raise RuntimeError(f"the bridge did not connect: {first}")

    def _read(self):
        for line in self.stdout:
            at = time.time_ns()
            frame = json.loads(line)
            if "bridge" in frame:
                self.hello.put(frame)
            elif frame.get("id") in self.replies:
                self.replies[frame["id"]].put((at, frame))
            else:
                self.events.put((at, frame))

    def call(self, method, timeout=60, **params):
        """``(result, milliseconds, sent_ns)``."""
        with self.lock:
            self.next += 1
            ident, box = self.next, queue.Queue()
            self.replies[ident] = box
            sent = time.time_ns()
            self.stdin.write((json.dumps({"jsonrpc": "2.0", "id": ident, "method": method, "params": params}) + "\n").encode())
            self.stdin.flush()
        at, frame = box.get(timeout=timeout)
        del self.replies[ident]
        if "error" in frame:
            raise RuntimeError(f"{method}: {frame['error']}")
        return frame["result"], (at - sent) / 1e6, sent

    def close(self):
        self.stdin.close()
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()


def dist(samples) -> dict:
    if not samples:
        return {"n": 0}
    s = sorted(samples)
    at = lambda p: round(s[min(len(s) - 1, round((len(s) - 1) * p))], 1)
    return {"n": len(s), "p50": at(0.5), "p95": at(0.95), "max": round(s[-1], 1), "mean": round(statistics.fmean(s), 1)}


def ping(client: Client, sid: str, samples: dict) -> None:
    """One measured reply, with the composer's completion call running through it."""
    while not client.events.empty():
        client.events.get_nowait()
    _, ack, sent = client.call("prompt.submit", session_id=sid, input_id=str(uuid.uuid4()), text="BENCH-PING")
    samples["ack_ms"].append(ack)
    first, deadline, typed = None, time.monotonic() + 60, 0.0
    while time.monotonic() < deadline:
        if time.monotonic() - typed > 0.25:
            typed = time.monotonic()
            samples["typing_ms"].append(client.call("complete.slash", text="/mod", session_id=sid)[1])
        try:
            at, frame = client.events.get(timeout=0.05)
        except queue.Empty:
            continue
        event = frame.get("params") or {}
        if event.get("session_id") != sid:
            continue
        kind, text = event.get("type"), str((event.get("payload") or {}).get("text") or "")
        if kind == "message.delta" and text:
            if first is None:
                first = at
                samples["ttft_ms"].append((at - sent) / 1e6)
            samples["delta_lag_ms"] += [(at - int(stamp.split("]")[0])) / 1e6
                                        for stamp in text.split("[")[1:] if "]" in stamp]
        elif kind == "message.complete":
            return
    raise RuntimeError("a measured reply did not finish within 60 s")


def ps(*args: str) -> str:
    return subprocess.run(["ps", *args], capture_output=True, text=True, check=True, timeout=30).stdout


def descendants(pid: int) -> int:
    """Processes under *pid*, to show where the work ran."""
    parents: dict[int, list[int]] = {}
    for line in ps("-axo", "pid=,ppid=").splitlines():
        kid, parent = map(int, line.split())
        parents.setdefault(parent, []).append(kid)
    found, todo = 0, [pid]
    while todo:
        kids = parents.get(todo.pop(), [])
        found += len(kids)
        todo += kids
    return found


def cpu_seconds(pid: int) -> float:
    if sys.platform == "linux":
        fields = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8").rpartition(")")[2].split()
        return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    total = 0.0
    for part in ps("-o", "time=", "-p", str(pid)).strip().split(":"):  # [hours:]minutes:seconds.hundredths
        total = total * 60 + float(part)
    return total


def thread_count(pid: int) -> int:
    if sys.platform == "linux":
        return len(os.listdir(f"/proc/{pid}/task"))
    return len(ps("-M", "-p", str(pid)).splitlines()) - 1


def measure(client: Client, loader: Client, count: int, seconds: float, pid: int, out: Path) -> tuple[dict, dict]:
    """One level once: its facts, and its raw samples."""
    samples: dict = {name: [] for name in METRICS}
    row: dict = {"subagents": count, "load_before": os.getloadavg()[0]}
    chat = client.call("session.create", source="gui", request_id=str(uuid.uuid4()))[0]["session_id"]
    ping(client, chat, {name: [] for name in METRICS})  # builds the agent; not a sample
    calls = out / "work"
    before = set(calls.iterdir())
    until = time.time() + 15 + seconds
    if count:
        busy = loader.call("session.create", source="gui", request_id=str(uuid.uuid4()))[0]["session_id"]
        loader.call("prompt.submit", session_id=busy, input_id=str(uuid.uuid4()), text=f"BENCH-LOAD {count} {until}")
        time.sleep(15)  # every subagent is built and in its loop
    began, cpu = time.time(), cpu_seconds(pid)
    while time.time() < began + seconds:
        ping(client, chat, samples)
        time.sleep(0.3)
    ended = time.time()
    row["gateway_cpu_s"] = round(cpu_seconds(pid) - cpu, 1)
    for line in (out / "probe.jsonl").read_text(encoding="utf-8").splitlines():
        try:
            name, at, value = json.loads(line)
        except ValueError:  # the line being written
            continue
        if began <= at <= ended:
            samples[name].append(value)
    row["loop_stalled_ms"] = round(sum(v for v in samples["loop_lag_ms"] if v > 100), 1)
    row["measured_s"] = round(ended - began, 1)
    written = [path.name for path in set(calls.iterdir()) - before]
    row["files_written_by_subagents"] = len(written)
    row["subagents_that_worked"] = len({name.split("-")[0] for name in written})
    row["threads"] = thread_count(pid)
    row["child_processes"] = descendants(pid)
    row["load_after"] = os.getloadavg()[0]
    if row["subagents_that_worked"] != count:
        print(f"WARNING: {count} subagents asked for, {row['subagents_that_worked']} wrote a file", flush=True)
    time.sleep(12)  # the subagents end and report back
    return row, samples


def pooled(count: int, runs: list[tuple[dict, dict]]) -> dict:
    """Every round of one level as one row."""
    facts = [row for row, _ in runs]
    row: dict = {"subagents": count, "rounds": len(runs),
                 "load_before": min(f["load_before"] for f in facts), "load_after": max(f["load_after"] for f in facts)}
    row.update({name: dist([v for _, samples in runs for v in samples[name]]) for name in METRICS})
    row.update({key: round(sum(f[key] for f in facts), 1) for key in ("loop_stalled_ms", "measured_s", "gateway_cpu_s")})
    return row


def table(rows) -> str:
    lines = ["| subagents | load | " + " | ".join(f"{m} p50 / p95 / max" for m in METRICS) + " | loop stalled | gateway CPU |",
             "|" + "---|" * (len(METRICS) + 4)]
    for r in rows:
        cells = [f"{r[m].get('p50')} / {r[m].get('p95')} / {r[m].get('max')}" for m in METRICS]
        lines.append(f"| {r['subagents']} | {r['load_before']:.0f}-{r['load_after']:.0f} | " + " | ".join(cells)
                     + f" | {r['loop_stalled_ms'] / r['measured_s'] / 10:.1f}% | {r['gateway_cpu_s'] / r['measured_s'] * 100:.0f}% |")
    return "\n".join(lines)


def boot(args, out: Path, tree: Path, base: Path, work: Path, port: str, procs: list) -> tuple[Client, int]:
    """An isolated gateway with its home and logs in *base*, and a client attached to it."""
    home = base / "home" / "hermes"
    home.mkdir(parents=True)
    (base / "probe.jsonl").touch()
    # An environment of its own: nothing of the caller's Hermes, its keys or its session gets in.
    env = {"PATH": os.environ["PATH"], "LANG": "C.UTF-8", "HOME": str(base / "home"), "HERMES_HOME": str(home),
           "PYTHONPATH": str(tree), "PYTHONDONTWRITEBYTECODE": "1", "BENCH_WORK": str(work), "TERMINAL_CWD": str(tree)}
    config = {"model": {"default": "stub", "provider": "custom", "api_mode": "chat_completions", "api_key": "stub",
                        "base_url": f"http://127.0.0.1:{port}/v1", "context_length": 200000},
              "memory": {"memory_enabled": False, "user_profile_enabled": False},
              "terminal": {"cwd": str(tree)},
              "delegation": {"max_concurrent_children": 16, **json.loads(args.delegation)}}
    (home / "config.yaml").write_text(json.dumps(config), encoding="utf-8")  # JSON is YAML
    gateway = subprocess.Popen([args.python, "-B", str(Path(__file__).resolve()), "--gateway", str(base)], cwd=tree,
                               env=env, stdin=subprocess.DEVNULL, stdout=open(base / "gateway.log", "wb"),
                               stderr=subprocess.STDOUT, start_new_session=True)
    procs.append(gateway)
    deadline = time.monotonic() + 180
    while True:
        if gateway.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError(f"the gateway did not start; see {base}/gateway.log")
        time.sleep(1)
        try:
            return Client(args.python, out / "bridge.py", env), gateway.pid
        except (RuntimeError, queue.Empty):
            continue


def run(args) -> int:
    out, tree = Path(args.out).resolve(), Path(args.tree).resolve()
    work = out / "work"
    work.mkdir(parents=True)
    scripts = tree / "apps/desktop-gpui/scripts"  # the bridge exactly as the client embeds it (src/gateway.rs)
    (out / "bridge.py").write_text("\n".join((scripts / n).read_text(encoding="utf-8")
                                   for n in ("plugin_routes.py", "workflow_routes.py", "gateway_bridge.py")), encoding="utf-8")
    procs: list = []
    clients: list = []
    try:
        procs.append(subprocess.Popen([sys.executable, str(Path(__file__).resolve()), "--stub", str(out / "port")],
                                      env={"PATH": os.environ["PATH"], "BENCH_WORK": str(work)}, start_new_session=True))
        deadline = time.monotonic() + 30
        while not (out / "port").exists() or not (out / "port").read_text():
            if time.monotonic() > deadline:
                raise RuntimeError("the stub model did not start")
            time.sleep(0.1)
        port = (out / "port").read_text()
        client, pid = boot(args, out, tree, out, work, port, procs)
        clients.append(client)
        loader = client
        if args.separate:
            loader, _ = boot(args, out, tree, out / "separate", work, port, procs)
            clients.append(loader)
        time.sleep(10)  # its own start-up work
        rows, runs = [], {}
        # Every level once a round, so a change in the host's own load falls on all of them.
        for _ in range(args.rounds):
            for count in [int(level) for level in args.levels.split(",")]:
                runs.setdefault(count, []).append(measure(client, loader, count, args.seconds, pid, out))
                print(json.dumps(runs[count][-1][0]), flush=True)
                rows = [pooled(level, done) for level, done in runs.items()]
                report = {"tree": str(tree), "label": args.label, "rows": rows,
                          "rounds": [facts for done in runs.values() for facts, _ in done]}
                (out / "report.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
        print(table(rows))
        return 0
    finally:
        for client in clients:
            client.close()
        for proc in reversed(procs):
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tree")
    ap.add_argument("--python", default=sys.executable)
    ap.add_argument("--out")
    ap.add_argument("--label", default="")
    ap.add_argument("--levels", default="0,2,4,8")
    ap.add_argument("--seconds", type=float, default=30, help="measured time per level, per round")
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--separate", action="store_true", help="run the subagents in a second gateway process")
    ap.add_argument("--delegation", default="{}", help="extra delegation config, as JSON")
    ap.add_argument("--compare", nargs=2, metavar=("BEFORE", "AFTER"))
    ap.add_argument("--stub", help=argparse.SUPPRESS)
    ap.add_argument("--gateway", help=argparse.SUPPRESS)
    args = ap.parse_args()
    if args.stub:
        stub_main(args.stub)
        return 0
    if args.gateway:
        return gateway_main(args.gateway)
    if args.compare:
        for path in args.compare:
            report = json.loads(Path(path).read_text(encoding="utf-8"))
            print(f"{report['label'] or path}\n{table(report['rows'])}\n")
        return 0
    if not (args.tree and args.out):
        ap.error("--tree and --out are required")
    return run(args)


if __name__ == "__main__":
    sys.exit(main())
