import asyncio
import importlib.util
import json
import logging
import sys
from pathlib import Path

import pytest

pytest.importorskip("websockets")

from websockets.asyncio.client import connect
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed

BRIDGE = Path(__file__).resolve().parents[2] / "apps/desktop-gpui/scripts/gateway_bridge.py"
CHUNKS = 480
CHUNK = ("## Trace\n\n```python\n" + "print('frame')\n" * 140 + "```\n") * 3


def frame(kind, **payload):
    return json.dumps({"jsonrpc": "2.0", "method": "event", "params": {
        "type": kind, "session_id": "repro", "payload": payload,
    }})


async def client(path, url):
    sys.path.insert(0, str(Path(path).parent))  # the bridge imports its sibling modules
    spec = importlib.util.spec_from_file_location("bridge_under_test", path)
    bridge = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bridge)
    async with connect(url, ping_interval=1, ping_timeout=2, close_timeout=1) as ws:
        if hasattr(bridge, "PipeOutput"):
            output = bridge.PipeOutput()
            logging.basicConfig(level=logging.INFO)
            await bridge.relay(ws, None, output, logging.getLogger("test"))
            await output.finish()
        else:
            await bridge.receive_gateway(ws)


async def assert_slow_pipe_survives(path, stall):
    attached = asyncio.Event()
    dropped = asyncio.Event()
    frames = [frame("message.start")]
    frames.extend(frame("message.delta", index=index, text=CHUNK) for index in range(CHUNKS))
    frames.append(frame("message.complete", text="turn-finished"))

    async def gateway(ws):
        attached.set()
        try:
            for message in frames:
                await ws.send(message)
            await ws.wait_closed()
        except ConnectionClosed:
            pass
        finally:
            print(f"gateway closed code={ws.close_code} reason={ws.close_reason!r}", flush=True)
            dropped.set()

    async with serve(gateway, "127.0.0.1", 0, ping_interval=1, ping_timeout=2, close_timeout=1) as server:
        port = server.sockets[0].getsockname()[1]
        # A real OS pipe. Leave stdout undrained until the simulated UI wakes up.
        process = await asyncio.create_subprocess_exec(
            sys.executable, "-B", "-u", __file__, "--client", str(path), f"ws://127.0.0.1:{port}",
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        )
        try:
            await asyncio.wait_for(attached.wait(), timeout=10)
            try:
                await asyncio.wait_for(dropped.wait(), timeout=stall)
            except TimeoutError:
                pass
            assert not dropped.is_set(), "WebSocket closed while the UI pipe was stalled"
            received = []
            for _ in frames:
                line = await asyncio.wait_for(process.stdout.readline(), timeout=5)
                received.append(json.loads(line))
            assert received == [json.loads(message) for message in frames]
            assert not dropped.is_set()
            print(f"PASS: {len(received)} ordered frames, {sum(map(len, frames))} bytes, {stall}s UI stall", flush=True)
        finally:
            if process.returncode is None:
                process.terminate()
            await asyncio.wait_for(process.communicate(), timeout=5)


def test_slow_native_pipe_consumer_keeps_the_websocket_alive():
    """Leave a real pipe blocked past the fake gateway's keepalive deadline."""
    asyncio.run(assert_slow_pipe_survives(BRIDGE, 5))


if __name__ == "__main__":
    if sys.argv[1] == "--client":
        asyncio.run(client(*sys.argv[2:]))
    else:
        asyncio.run(assert_slow_pipe_survives(Path(sys.argv[1]), float(sys.argv[2])))
