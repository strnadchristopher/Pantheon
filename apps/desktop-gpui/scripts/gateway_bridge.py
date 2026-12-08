"""Private pipe-to-WebSocket adapter for the native viewer.

The packaged Hermes interpreter supplies the canonical attach client and its
WebSocket dependency. The GPUI process owns all RPC, state, and presentation.
"""
import asyncio
from http.client import HTTPConnection, HTTPException
import json
from pathlib import Path
import queue
import re
import sys
import threading
from urllib.parse import urlsplit

FRAME_LIMIT = 8 * 1024 * 1024


def write(frame):
    body = json.dumps(frame, ensure_ascii=False, separators=(",", ":")) + "\n"
    sys.stdout.buffer.write(body.encode("utf-8", errors="backslashreplace"))
    sys.stdout.buffer.flush()


def read():
    line = sys.stdin.buffer.readline(FRAME_LIMIT + 1)
    if len(line) > FRAME_LIMIT:
        raise ValueError("frame_limit")
    return line


async def receive_input(ws, reads):
    # A daemon reader permits orderly exit even when the gateway closes first.
    loop = asyncio.get_running_loop()
    incoming = queue.Queue(maxsize=1)
    wake = asyncio.Event()

    def reader():
        while True:
            try:
                line = read()
            except (OSError, ValueError):
                line = b""
            incoming.put(line)
            try:
                loop.call_soon_threadsafe(wake.set)
            except RuntimeError:
                return
            if not line:
                return

    threading.Thread(target=reader, daemon=True).start()
    while True:
        await wake.wait()
        wake.clear()
        while not incoming.empty():
            line = incoming.get_nowait()
            if not line:
                return
            frame = json.loads(line)
            if "http_get" in frame or "http_post" in frame:
                try:
                    reads.put_nowait(frame)
                except asyncio.QueueFull:
                    write(workflow_reply(frame["id"], error="gateway_busy"))
            else:
                await ws.send(line.rstrip(b"\n").decode("utf-8"))


def read_workflow(frame, endpoint):
    from hermes_cli.gateway_runtime_attach import TicketUnavailable, mint_ticket
    from hermes_cli.profiles import get_active_profile_name, profile_matches_home
    from hermes_constants import reset_hermes_home_override, set_hermes_home_override

    home = Path(endpoint.profile_id)
    token = set_hermes_home_override(str(home))
    try:
        profile = get_active_profile_name()
    finally:
        reset_hermes_home_override(token)
    if not profile_matches_home(profile, home):
        return workflow_reply(frame["id"], error="profile_scope_mismatch")

    # api_origin is the discovered endpoint already validated by local_target.
    target = urlsplit(endpoint.api_origin)
    connection = HTTPConnection(target.hostname, target.port, timeout=12)
    try:
        method, path, body = workflow_request(frame, profile)
        ticket = mint_ticket(home, endpoint, purpose="native-http")
        headers = {"X-Hermes-Gateway-Ticket": ticket}
        if body is not None:
            headers["Content-Type"] = "application/json"
        connection.request(method, path, body=body, headers=headers)
        with connection.getresponse() as response:
            if not 200 <= response.status < 300:
                return workflow_reply(frame["id"], error=f"http_{response.status}", code=response.status)
            body = response.read(FRAME_LIMIT + 1)
        if len(body) > FRAME_LIMIT:
            return workflow_reply(frame["id"], error="page_response_too_large")
        reply = workflow_reply(frame["id"], result=json.loads(body))
        if len(json.dumps(reply, ensure_ascii=False).encode("utf-8", errors="backslashreplace")) + 1 > FRAME_LIMIT:
            return workflow_reply(frame["id"], error="page_response_too_large")
        return reply
    except (HTTPException, OSError, TicketUnavailable, ValueError, RecursionError):
        return workflow_reply(frame["id"], error="gateway_read_failed")
    finally:
        connection.close()


async def receive_reads(reads, endpoint):
    while True:
        write(await asyncio.to_thread(read_workflow, await reads.get(), endpoint))


async def receive_gateway(ws):
    async for message in ws:
        if isinstance(message, str):
            write(json.loads(message))


def local_target(url):
    target = urlsplit(url)
    return (target.scheme == "ws" and target.hostname in {"127.0.0.1", "::1"}
            and target.port is not None and target.path == "/api/ws"
            and not (target.username or target.password or target.query or target.fragment))


async def connect(start):
    from hermes_cli.gateway_client import GATEWAY_WS_PROTOCOL, gateway_ws_target
    from hermes_cli.gateway_runtime_attach import attach_gateway, scrub_client_launch_env
    from hermes_constants import get_hermes_home
    from websockets.asyncio.client import connect as WebSocket

    class LocalOnly(WebSocket):
        def process_redirect(self, exc):
            # A one-use private grant belongs to the endpoint from canonical discovery.
            return exc

    scrub_client_launch_env()
    attached = await asyncio.to_thread(attach_gateway, get_hermes_home(), start=start, timeout=20)
    if attached.ticket is None:
        reason = attached.receipt.reason_code or attached.receipt.state
        safe_reason = reason if re.fullmatch(r"[a-z0-9_]{1,80}", reason) else "unavailable"
        write({"bridge": "error", "reason": safe_reason})
        return

    endpoint = attached.receipt.endpoint
    url, protocols = gateway_ws_target(endpoint, attached.ticket)
    if not local_target(url):
        write({"bridge": "error", "reason": "local_endpoint_required"})
        return
    async with LocalOnly(url, subprotocols=protocols, proxy=None, open_timeout=5,
                         close_timeout=1, max_size=FRAME_LIMIT) as ws:
        if ws.subprotocol != GATEWAY_WS_PROTOCOL:
            write({"bridge": "error", "reason": "protocol_mismatch"})
            return
        write({"bridge": "connected", "instance_id": endpoint.instance_id,
               "profile_id": endpoint.profile_id})
        reads = asyncio.Queue(maxsize=4)
        tasks = [asyncio.create_task(part) for part in (
            receive_input(ws, reads), receive_gateway(ws), receive_reads(reads, endpoint),
        )]
        done, pending = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        for task in pending:
            task.cancel()
        await asyncio.gather(*pending, return_exceptions=True)
        for task in done:
            task.result()


if __name__ == "__main__":
    try:
        asyncio.run(connect(sys.argv[1:] == ["--start"]))
    except ImportError:
        write({"bridge": "error", "reason": "hermes_runtime_missing"})
    except Exception:
        # Exception strings can include request headers and local profile paths.
        write({"bridge": "error", "reason": "connection_failed"})
