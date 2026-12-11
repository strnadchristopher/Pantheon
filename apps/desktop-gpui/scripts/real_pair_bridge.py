#!/usr/bin/env python3
"""The client's interpreter for the real-pair run: swaps the synthetic fixture for the real bridge.

The release client is launched in its fixture mode (the only mode that writes the probe state the
journey reads) with ``--python`` pointing here. The client pipes its embedded fixture script on stdin
ahead of the protocol frames; this reads exactly that many bytes, drops them, and runs the project
interpreter on the same embedded bridge the client ships (``plugin_routes`` + ``workflow_routes`` +
``gateway_bridge``, concatenated as ``src/gateway.rs`` does) in ``--attach`` mode, so every frame
travels the production path to the gateway serving ``HERMES_HOME``.

With ``REAL_PAIR_WIRE_DIR`` set, every request the client sends is also logged (method and a short
form of its params) to ``wire-<pid>.jsonl`` there; replies and events pass straight through.

Environment: REAL_PAIR_PYTHON (interpreter with the project's dependencies), REAL_PAIR_BRIDGE (the
concatenated bridge file), REAL_PAIR_TREE (the source tree on PYTHONPATH).
"""
import json
import os
import re
import subprocess
import sys
import time

bootstrap = sys.argv[sys.argv.index("-c") + 1]
remaining = int(re.search(r"read\((\d+)\)", bootstrap).group(1))
while remaining:
    chunk = os.read(0, remaining)  # unbuffered: the protocol frames after it stay in the pipe
    if not chunk:
        sys.exit(1)
    remaining -= len(chunk)
python = os.environ["REAL_PAIR_PYTHON"]
os.environ["PYTHONPATH"] = os.environ["REAL_PAIR_TREE"]
os.environ["PYTHONDONTWRITEBYTECODE"] = "1"
argv = [python, "-B", "-u", os.environ["REAL_PAIR_BRIDGE"], "--attach"]
wire = os.environ.get("REAL_PAIR_WIRE_DIR")
if not wire:
    os.execv(python, argv)

child = subprocess.Popen(argv, stdin=subprocess.PIPE)
log = open(os.path.join(wire, f"wire-{os.getpid()}.jsonl"), "a", encoding="utf-8")
with os.fdopen(0, "rb", buffering=0) as source:
    buffered = b""
    while chunk := source.read(65536):
        child.stdin.write(chunk)
        child.stdin.flush()
        buffered += chunk
        *lines, buffered = buffered.split(b"\n")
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
child.stdin.close()
sys.exit(child.wait())
