"""Private pipe-to-WebSocket adapter for the native viewer.

The packaged Hermes interpreter supplies the canonical attach client and its
WebSocket dependency. The GPUI process owns all RPC, state, and presentation.
"""
import asyncio
import base64
from contextlib import suppress
from http.client import HTTPConnection, HTTPException
import json
import logging
from logging.handlers import RotatingFileHandler
from pathlib import Path
import queue
import re
import sys
import threading
import time
from urllib.parse import urlencode, urlsplit
import zlib
# Embedded builds already define these doors. Direct module imports use the
# same pure sibling modules, making this source independently testable too.
if "native_plugin_request" not in globals():
    from plugin_routes import native_plugin_request
if "workflow_request" not in globals():
    from workflow_routes import workflow_reply, workflow_request

FRAME_LIMIT = 8 * 1024 * 1024
OUTPUT_LIMIT = 64 * 1024 * 1024
OUTPUT_FRAMES = 8192
_WIRE_COMPRESSION_HEADER = "X-Hermes-Wire-Compression"
_WIRE_COMPRESSION_ALGO = "deflate-stream"
_DEFLATE_SYNC_TAIL = b"\x00\x00\xff\xff"


class _DeflateCodec:
    def __init__(self):
        self._enc = zlib.compressobj(6, zlib.DEFLATED, -15)
        self._dec = zlib.decompressobj(-15)

    def encode(self, text: str) -> bytes:
        raw = self._enc.compress(text.encode("utf-8")) + self._enc.flush(zlib.Z_SYNC_FLUSH)
        if raw.endswith(_DEFLATE_SYNC_TAIL):
            raw = raw[:-4]
        return b"\x01" + raw

    def decode(self, data: bytes) -> str:
        if not data or data[0] != 1:
            raise ValueError("unsupported binary ws frame")
        plain = self._dec.decompress(data[1:] + _DEFLATE_SYNC_TAIL, FRAME_LIMIT)
        if self._dec.unconsumed_tail:
            raise ValueError("frame_limit")
        if self._dec.eof:
            raise ValueError("stream_ended")
        return plain.decode("utf-8")


class OutputBacklogFull(Exception):
    pass


class PipeOutput:
    """The WebSocket reader can service control frames while the UI stops reading."""

    def __init__(self):
        self.loop = asyncio.get_running_loop()
        self.frames = queue.SimpleQueue()
        self.lock = threading.Lock()
        self.depth = 0
        self.bytes = 0
        self.finished = asyncio.Event()
        threading.Thread(target=self._write, daemon=True).start()

    def send(self, frame):
        body = json.dumps(frame, ensure_ascii=False, separators=(",", ":")) + "\n"
        self.send_text(body)

    def send_text(self, body):
        encoded = body.encode("utf-8", errors="backslashreplace")
        with self.lock:
            if (len(encoded) > FRAME_LIMIT or self.depth >= OUTPUT_FRAMES
                    or self.bytes + len(encoded) > OUTPUT_LIMIT):
                raise OutputBacklogFull
            self.depth += 1
            self.bytes += len(encoded)
            self.frames.put(encoded)

    def _write(self):
        try:
            while (body := self.frames.get()) is not None:
                sys.stdout.buffer.write(body)
                sys.stdout.buffer.flush()
                with self.lock:
                    self.depth -= 1
                    self.bytes -= len(body)
        except OSError:
            pass
        finally:
            try:
                self.loop.call_soon_threadsafe(self.finished.set)
            except RuntimeError:
                pass

    async def finish(self):
        self.frames.put(None)
        await self.finished.wait()


class ConnectionStats:
    def __init__(self):
        self.started = self.last_frame = time.monotonic()
        self.messages = 0
        self.running = set()

    def observe(self, message):
        self.last_frame = time.monotonic()
        self.messages += 1
        # Only a frame naming one of these can change `running`; the rest (most of them, and
        # every transcript row) are never parsed here.
        if '"running"' not in message and '"message.start"' not in message and '"message.complete"' not in message:
            return
        # Large replies (e.g. session.resume with 2,000 messages + 20KB info block) carry
        # `session_id` near the start and `running` before `info`; avoid a 12ms full json.loads
        # just for disconnect stats.
        if len(message) > 16384 and '"method":"event"' not in message[:256]:
            head = message[:512]
            m_sid = re.search(r'"session_id"\s*:\s*"([^"]+)"', head)
            run_idx = message.rfind('"running"')
            m_run = (
                re.match(r'"running"\s*:\s*(true|false)', message[run_idx : run_idx + 24])
                if run_idx != -1
                else None
            )
            if m_sid is None and run_idx != -1:
                m_sid = re.search(r'"session_id"\s*:\s*"([^"]+)"', message[max(0, run_idx - 2048) : run_idx + 2048])
            if m_sid and m_run:
                if m_run.group(1) == "true":
                    self.running.add(m_sid.group(1))
                else:
                    self.running.discard(m_sid.group(1))
                return
        frame = json.loads(message)
        payload = frame.get("params") if frame.get("method") == "event" else frame.get("result")
        if not isinstance(payload, dict):
            return
        sid = payload.get("session_id")
        if not isinstance(sid, str):
            return
        kind = payload.get("type")
        if kind == "message.start" or payload.get("running") is True:
            self.running.add(sid)
        elif kind == "message.complete" or payload.get("running") is False:
            self.running.discard(sid)


def connection_log(home):
    logger = logging.getLogger("hermes.desktop-gpui.bridge")
    try:
        logs = Path(home) / "logs"
        logs.mkdir(parents=True, exist_ok=True)
        handler = RotatingFileHandler(logs / "desktop-gpui.log", maxBytes=256 * 1024,
                                      backupCount=1, encoding="utf-8")
        handler.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(message)s"))
        logger.addHandler(handler)
        logger.propagate = False
        logger.setLevel(logging.INFO)
    except OSError:
        pass
    return logger


AUDIO_PATHS = {"transcribe": "/api/audio/transcribe-stream", "speak": "/api/audio/speak-stream",
               # Dictation's live words: display-only partials re-transcribed by a provider with no
               # live wire; the composer still uploads its clip for the text it inserts.
               "transcribe_preview": "/api/audio/transcribe-stream"}
AUDIO_QUERY = {"transcribe_preview": {"mode": "preview"}}
AUDIO_STREAMS = 4
AUDIO_FRAME_LIMIT = 4 * 1024 * 1024


class AudioStreams:
    """Voice sockets beside the gateway dial: the same loopback owner, a fresh one-use
    ``interactive`` grant per socket (the audio routes redeem exactly that), and the verified
    profile. PCM crosses the pipe as base64; nothing is logged or stored."""

    def __init__(self, endpoint, output, dial=None):
        self.endpoint = endpoint
        self.output = output
        self.dial = dial or self._dial
        self.streams = {}

    def closed(self, stream, reason):
        self.output.send({"audio_in": "closed", "stream": stream, "reason": reason})

    async def handle(self, frame):
        stream = frame.get("stream")
        if not isinstance(stream, int) or isinstance(stream, bool) or stream < 0:
            return
        op = frame.get("audio")
        if op == "open":
            socket = frame.get("socket")
            if stream in self.streams or len(self.streams) >= AUDIO_STREAMS or socket not in AUDIO_PATHS:
                self.closed(stream, "refused")
                return
            queue_ = asyncio.Queue(maxsize=1024)
            task = asyncio.create_task(self._run(stream, socket, queue_))
            self.streams[stream] = (queue_, task)
        elif op in ("pcm", "send"):
            entry = self.streams.get(stream)
            if entry is None:
                return
            try:
                if op == "pcm":
                    item = base64.b64decode(frame.get("data") or "", validate=True)
                else:
                    message = frame.get("message")
                    if not isinstance(message, dict):
                        return
                    item = json.dumps(message, ensure_ascii=False, separators=(",", ":"))
                entry[0].put_nowait(item)
            except (ValueError, asyncio.QueueFull):
                self.cancel(stream)
                self.closed(stream, "backlog")
        elif op == "close":
            self.cancel(stream)

    def cancel(self, stream):
        entry = self.streams.pop(stream, None)
        if entry is not None:
            entry[1].cancel()

    def cancel_all(self):
        for stream in list(self.streams):
            self.cancel(stream)

    async def _dial(self, socket):
        from hermes_cli.gateway_client import GATEWAY_WS_PROTOCOL, gateway_ws_target
        from hermes_cli.gateway_runtime_attach import mint_ticket
        from websockets.asyncio.client import connect as WebSocket

        class LocalOnly(WebSocket):
            def process_redirect(self, exc):
                return exc

        profile = endpoint_profile(self.endpoint)
        ticket = await asyncio.to_thread(mint_ticket, Path(self.endpoint.profile_id), self.endpoint)
        url, protocols = gateway_ws_target(self.endpoint, ticket)
        if not local_target(url):
            raise PermissionError("local_endpoint_required")
        url = url[: -len("/api/ws")] + AUDIO_PATHS[socket] + "?" + urlencode(
            {"profile": profile, **AUDIO_QUERY.get(socket, {})})
        ws = await LocalOnly(url, subprotocols=protocols, proxy=None, open_timeout=5, close_timeout=1,
                             max_size=AUDIO_FRAME_LIMIT, compression=None)
        if ws.subprotocol != GATEWAY_WS_PROTOCOL:
            await ws.close()
            raise PermissionError("protocol_mismatch")
        return ws

    async def _run(self, stream, socket, queue_):
        reason = "closed"
        cancelled = False
        ws = None
        try:
            ws = await self.dial(socket)

            async def pump():
                while True:
                    await ws.send(await queue_.get())

            sender = asyncio.create_task(pump())
            try:
                async for message in ws:
                    if isinstance(message, bytes):
                        self.output.send({"audio_in": "pcm", "stream": stream,
                                          "data": base64.b64encode(message).decode("ascii")})
                        continue
                    try:
                        parsed = json.loads(message)
                    except ValueError:
                        continue
                    if isinstance(parsed, dict):
                        self.output.send({"audio_in": "message", "stream": stream, "message": parsed})
            finally:
                sender.cancel()
                await asyncio.gather(sender, return_exceptions=True)
        except asyncio.CancelledError:
            cancelled = True
        except PermissionError as exc:
            reason = str(exc) if re.fullmatch(r"[a-z_]{1,40}", str(exc)) else "refused"
        except Exception as exc:  # health: allow BLE001 -- only a category crosses the pipe
            reason = "ticket_unavailable" if type(exc).__name__ == "TicketUnavailable" else "stream_failed"
        finally:
            if ws is not None:
                with suppress(OSError):
                    await ws.close()
            if not cancelled:
                self.streams.pop(stream, None)
                self.closed(stream, reason)


def audio_frame(line):
    """The audio-channel frame in a pipe line, or None (JSON-RPC passes through unparsed)."""
    if b'"audio"' not in line:
        return None
    try:
        frame = json.loads(line)
    except ValueError:
        return None
    if isinstance(frame, dict) and "jsonrpc" not in frame and isinstance(frame.get("audio"), str):
        return frame
    return None


def read():
    line = sys.stdin.buffer.readline(FRAME_LIMIT + 1)
    if len(line) > FRAME_LIMIT:
        raise ValueError("frame_limit")
    return line


async def send_gateway_frame(ws, line, codec):
    text = line.rstrip(b"\n").decode("utf-8")
    await ws.send(codec.encode(text) if codec is not None else text)


async def receive_input(ws, reads, output, endpoint, codec=None, audio=None):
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
            if audio is not None and (voice := audio_frame(line)) is not None:
                await audio.handle(voice)
                continue
            if b'"voice_live"' in line and b'"jsonrpc"' not in line:
                # The native Live lane shares the authenticated, optionally compressed socket.
                await send_gateway_frame(ws, line, codec)
                continue
            if (b'"native_plugin"' not in line and b'"http_get"' not in line and b'"http_post"' not in line
                    and b'"http_put"' not in line):
                # Ordinary requests pass through unparsed.
                await ws.send(line.rstrip(b"\n").decode("utf-8"))
                continue
            frame = json.loads(line)
            if "native_plugin" in frame:
                try:
                    native = native_plugin_request(frame, endpoint_profile(endpoint), str(endpoint.profile_id))
                except (ValueError, TypeError, KeyError):
                    output.send(workflow_reply(frame["id"], error="plugin_request_refused"))
                    continue
                if isinstance(native, dict):
                    payload = json.dumps(native, ensure_ascii=False, separators=(",", ":"))
                    await ws.send(codec.encode(payload) if codec is not None else payload)
                    continue
            if {"http_get", "http_post", "http_put", "native_plugin"} & frame.keys():
                try:
                    reads.put_nowait(frame)
                except asyncio.QueueFull:
                    output.send({
                        "jsonrpc": "2.0", "id": frame["id"],
                        "error": {"code": -32603, "message": "gateway_busy"},
                    })
            else:
                await send_gateway_frame(ws, line, codec)


def endpoint_profile(endpoint):
    from hermes_cli.profiles import get_active_profile_name, profile_matches_home
    from agent.runtime_scope import bind_state, scope_for_profile

    home = Path(endpoint.profile_id)
    # The bridge only resolves a label. Secrets and terminal execution stay on
    # the gateway; do not hydrate either in this read-only label scope.
    with bind_state(scope_for_profile(home), secrets={}, terminal=False):
        profile = get_active_profile_name()
    # Custom HERMES_HOME has no registry label. The native ticket binds the
    # discovered home and resolves "current" there, never in the launch home.
    if profile == "custom":
        return "current"
    if not profile_matches_home(profile, home):
        raise ValueError("profile_scope_mismatch")
    return profile


def transcription_refusal(body):
    """A refused upload's ``detail`` as one short printable line, or None."""
    if len(body) > 16 * 1024:
        return None
    try:
        detail = json.loads(body).get("detail")
    except (ValueError, AttributeError):
        return None
    if not isinstance(detail, str):
        return None
    return "".join(ch for ch in " ".join(detail.split()) if ch.isprintable())[:200] or None


def read_workflow(frame, endpoint):
    from hermes_cli.gateway_runtime_attach import TicketUnavailable, mint_ticket
    home = Path(endpoint.profile_id)
    try:
        profile = endpoint_profile(endpoint)
    except ValueError:
        return workflow_reply(frame["id"], error="profile_scope_mismatch")

    # api_origin is the discovered endpoint already validated by local_target.
    target = urlsplit(endpoint.api_origin)
    connection = HTTPConnection(target.hostname, target.port, timeout=12)
    try:
        method, path, body = (native_plugin_request(frame, profile, str(endpoint.profile_id))
                              if "native_plugin" in frame else workflow_request(frame, profile))
        if "native_plugin" in frame:
            connection.timeout = frame["native_plugin"].get("timeout_secs", 30)
        ticket = mint_ticket(home, endpoint, purpose="native-http")
        headers = {"X-Hermes-Gateway-Ticket": ticket, "Accept-Encoding": "gzip"}
        if body is not None:
            headers["Content-Type"] = "application/json"
        connection.request(method, path, body=body, headers=headers)
        with connection.getresponse() as response:
            if not 200 <= response.status < 300:
                error = ({403: "plugin_disabled", 404: "plugin_unavailable", 405: "plugin_route_unavailable", 502: "plugin_failed", 504: "plugin_timeout"}.get(response.status)
                         if "native_plugin" in frame else None)
                if (response.status == 404 and frame.get("native_plugin", {}).get("plugin") == "hermes-genui"
                        and frame["native_plugin"]["route"].get("path", "").startswith("/blocks/")):
                    error = "board_unavailable"
                if frame.get("http_post") == "/api/audio/transcribe" and response.status in (400, 413, 422):
                    # A refused recording keeps the backend's reason for the composer notice.
                    detail = transcription_refusal(response.read(16 * 1024 + 1))
                    if detail:
                        return {"jsonrpc": "2.0", "id": frame["id"], "error": {
                            "code": response.status, "message": "transcription_failed", "data": {"detail": detail}}}
                return workflow_reply(frame["id"], error=error or f"http_{response.status}", code=response.status)
            body = response.read(FRAME_LIMIT + 1)
            encoding = (response.getheader("Content-Encoding") or "").lower()
        if len(body) > FRAME_LIMIT:
            return workflow_reply(frame["id"], error="page_response_too_large")
        if "gzip" in encoding:
            inflater = zlib.decompressobj(16 + zlib.MAX_WBITS)
            body = inflater.decompress(body, FRAME_LIMIT + 1)
            if len(body) > FRAME_LIMIT or inflater.unconsumed_tail:
                return workflow_reply(frame["id"], error="page_response_too_large")
        reply = workflow_reply(frame["id"], result=json.loads(body))
        if len(json.dumps(reply, ensure_ascii=False).encode("utf-8", errors="backslashreplace")) + 1 > FRAME_LIMIT:
            return workflow_reply(frame["id"], error="page_response_too_large")
        return reply
    except (HTTPException, OSError, TicketUnavailable, ValueError, RecursionError):
        return workflow_reply(frame["id"], error="gateway_read_failed")
    finally:
        connection.close()


async def receive_reads(reads, endpoint, output):
    while True:
        output.send(await asyncio.to_thread(read_workflow, await reads.get(), endpoint))


async def receive_gateway(ws, output, stats, codec=None):
    async for message in ws:
        if isinstance(message, bytes) and codec is not None:
            text = codec.decode(message)
            # LF only: ``splitlines`` would also cut JSON strings holding a raw U+2028/U+2029/U+0085.
            for item in text.split("\n"):
                if not item:
                    continue
                # On its way to the client before the disconnect bookkeeping reads it.
                output.send_text(item + "\n")
                stats.observe(item)
        elif isinstance(message, str):
            # Keep the pipe framing independent of WebSocket whitespace. The frame is on its way to
            # the client before the disconnect bookkeeping reads it.
            if "\n" in message:
                output.send(json.loads(message))
            else:
                output.send_text(message + "\n")
            stats.observe(message)


async def relay(ws, endpoint, output, logger, codec=None):
    stats = ConnectionStats()
    reason = "gateway_closed"
    reads = asyncio.Queue(maxsize=4)
    audio = AudioStreams(endpoint, output)
    tasks = {
        asyncio.create_task(receive_input(ws, reads, output, endpoint, codec=codec, audio=audio)): "ui_input_closed",
        asyncio.create_task(receive_gateway(ws, output, stats, codec=codec)): "gateway_closed",
        **{asyncio.create_task(receive_reads(reads, endpoint, output)): "workflow_failed" for _ in range(4)},
        asyncio.create_task(output.finished.wait()): "ui_output_closed",
    }
    try:
        done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        for task, task_reason in tasks.items():
            if task in done:
                reason = task_reason
                task.result()
    except OutputBacklogFull:
        reason = "ui_output_backlog_full"
    except Exception as exc:  # health: allow BLE001 -- bridge diagnostics must exclude payloads and handshake headers
        reason = type(exc).__name__
    finally:
        # Voice never outlives the gateway connection.
        audio.cancel_all()
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        now = time.monotonic()
        close_reason = ws.close_reason or ""
        if not re.fullmatch(r"[a-zA-Z0-9 _-]{0,80}", close_reason):
            close_reason = "[redacted]"
        logger.info(
            "ws closed reason=%s code=%s close_reason=%r age_s=%.3f in_flight_turn=%s "
            "messages=%d frame_backlog=%d last_frame_age_s=%.3f",
            reason, ws.close_code, close_reason, now - stats.started, bool(stats.running),
            stats.messages, output.depth, now - stats.last_frame,
        )


def local_target(url):
    target = urlsplit(url)
    return (target.scheme == "ws" and target.hostname in {"127.0.0.1", "::1"}
            and target.port is not None and target.path == "/api/ws"
            and not (target.username or target.password or target.query or target.fragment))


async def connect(start, output):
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
        output.send({"bridge": "error", "reason": safe_reason})
        return

    endpoint = attached.receipt.endpoint
    url, protocols = gateway_ws_target(endpoint, attached.ticket)
    if not local_target(url):
        output.send({"bridge": "error", "reason": "local_endpoint_required"})
        return
    # Local-only bridge (enforced by local_target above): skip deflate-stream on loopback
    # where raw TCP memcpy beats zlib level-6 CPU by ~30 ms on large transcript resumes.
    async with LocalOnly(url, subprotocols=protocols, proxy=None, open_timeout=5,
                         close_timeout=1, max_size=FRAME_LIMIT, compression=None) as ws:
        if ws.subprotocol != GATEWAY_WS_PROTOCOL:
            output.send({"bridge": "error", "reason": "protocol_mismatch"})
            return
        resp_headers = getattr(getattr(ws, "response", None), "headers", None) or {}
        codec = (_DeflateCodec()
                 if str(resp_headers.get(_WIRE_COMPRESSION_HEADER, "")).strip().lower() == _WIRE_COMPRESSION_ALGO
                 else None)
        output.send({"bridge": "connected", "instance_id": endpoint.instance_id,
                     "profile_id": endpoint.profile_id, "api_origin": endpoint.api_origin})
        await relay(ws, endpoint, output, connection_log(endpoint.profile_id), codec=codec)


async def main():
    output = PipeOutput()
    try:
        await connect(sys.argv[1:] == ["--start"], output)
    except ImportError:
        output.send({"bridge": "error", "reason": "hermes_runtime_missing"})
    except Exception:  # health: allow BLE001 -- startup failure is returned without private headers or paths
        # Exception strings can include request headers and local profile paths.
        output.send({"bridge": "error", "reason": "connection_failed"})
    finally:
        await output.finish()


if __name__ == "__main__":
    asyncio.run(main())
