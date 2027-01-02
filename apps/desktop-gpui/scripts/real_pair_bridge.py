#!/usr/bin/env python3
"""The client's interpreter for the real-pair run: swaps the synthetic fixture for the real bridge.

The release client is launched in its fixture mode (the only mode that writes the probe state the
journey reads) with ``--python`` pointing here. The client pipes its embedded fixture script on stdin
ahead of the protocol frames; this reads exactly that many bytes, drops them, and runs the project
interpreter on the same embedded bridge the client ships (``plugin_routes`` + ``workflow_routes`` +
``gateway_bridge``, concatenated as ``src/gateway.rs`` does) in ``--attach`` mode, so every frame
travels the production path to the gateway serving ``HERMES_HOME``.

The journey owns that gateway, as a service manager would. Otherwise the client, finding none during a
simulated outage, starts an ordinary one with no fake login, and every later check measures that one.

With ``REAL_PAIR_WIRE_DIR`` set, every request the client sends is also logged (method and a short
form of its params) to ``wire-<pid>.jsonl`` there; replies and events pass straight through. A
``slow.json`` there ({method: seconds}) holds those requests back, to widen a gap a local gateway
closes in a few milliseconds.

Environment: REAL_PAIR_PYTHON (interpreter with the project's dependencies), REAL_PAIR_BRIDGE (the
concatenated bridge file), REAL_PAIR_TREE (the source tree on PYTHONPATH).
"""
import json
import os
import re
import subprocess
import sys
import threading
import time


OWNED_BRIDGE = """
import runpy, sys
from hermes_cli import gateway_runtime_service
gateway_runtime_service.discover_existing_gateway_service = lambda *_args, **_kwargs: "the journey"
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name="__main__")
"""


def drop_fixture() -> None:
    """Read and discard the embedded fixture the client pipes ahead of the protocol frames."""
    bootstrap = sys.argv[sys.argv.index("-c") + 1]
    size = re.search(r"read\((\d+)\)", bootstrap)
    if size is None:
        sys.exit("real_pair_bridge: the client's bootstrap names no fixture size")
    remaining = int(size.group(1))
    while remaining:
        chunk = os.read(0, remaining)  # unbuffered: the protocol frames after it stay in the pipe
        if not chunk:
            sys.exit(1)
        remaining -= len(chunk)


def log_frames(lines, log) -> None:
    for line in lines:
        try:
            frame = json.loads(line)
            method = frame.get("method") or next((k for k in ("http_get", "http_post", "native_plugin") if k in frame), "?")
            params = frame.get("params") if "method" in frame else frame.get(method)
            log.write(json.dumps({"at": time.time(), "id": frame.get("id"), "method": method,
                                  "params": json.dumps(params)[:400]}) + "\n")
            log.flush()
        except (ValueError, AttributeError):
            pass


def delay_of(line, wire) -> float:
    try:
        with open(os.path.join(wire, "slow.json"), encoding="utf-8") as slow:
            return float(json.load(slow).get(json.loads(line).get("method"), 0))
    except (OSError, ValueError, AttributeError):
        return 0


def main() -> int:
    drop_fixture()
    python = os.environ["REAL_PAIR_PYTHON"]
    os.environ["PYTHONPATH"] = os.environ["REAL_PAIR_TREE"]
    os.environ["PYTHONDONTWRITEBYTECODE"] = "1"
    argv = [python, "-B", "-u", "-c", OWNED_BRIDGE, os.environ["REAL_PAIR_BRIDGE"], "--attach"]
    wire = os.environ.get("REAL_PAIR_WIRE_DIR")
    if not wire:
        os.execv(python, argv)

    child = subprocess.Popen(argv, stdin=subprocess.PIPE)
    stdin = child.stdin
    assert stdin is not None  # a PIPE
    # The bridge exits when the gateway goes away. Only it may hold the client's stdout, or the client
    # never sees its pipe close and believes a dead gateway is still connected.
    null = os.open(os.devnull, os.O_WRONLY)
    os.dup2(null, 1)
    os.close(null)
    writing = threading.Lock()

    def forward(line):
        with writing:
            try:
                stdin.write(line + b"\n")
                stdin.flush()
            except (OSError, ValueError):
                pass  # the bridge has gone

    with open(os.path.join(wire, f"wire-{os.getpid()}.jsonl"), "a", encoding="utf-8") as log, \
            os.fdopen(0, "rb", buffering=0) as source:
        buffered = b""
        while chunk := source.read(65536):
            buffered += chunk
            *lines, buffered = buffered.split(b"\n")
            for line in lines:
                if delay := delay_of(line, wire):
                    late = threading.Timer(delay, forward, [line])
                    late.daemon = True
                    late.start()
                else:
                    forward(line)
            log_frames(lines, log)
    stdin.close()
    try:  # the client closed its end: the bridge exits once it sees EOF
        return child.wait(timeout=30)
    except subprocess.TimeoutExpired:
        child.kill()
        return child.wait(timeout=10)


if __name__ == "__main__":
    sys.exit(main())
