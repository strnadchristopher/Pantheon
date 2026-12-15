"""Tests for wire-bytes optimizations: WS deflate-stream compression, compact JSON,
display-only/incremental resume helpers, compact session.list rows, ETag helpers,
and SSE-safe HTTP gzip middleware."""
from __future__ import annotations

import asyncio
import gzip
import json
import threading
import zlib

import pytest

from gateway.session_controls import _artifact_scan_row, _compact_list_row, _wire_etag
from tui_gateway.transport import serialize_frame
from tui_gateway.ws import (
    _DEFLATE_SYNC_TAIL,
    _WS_DECOMPRESS_MAX_BYTES,
    WSTransport,
    _decompress_wire_frame,
    _negotiate_wire_compression,
)


def test_serialize_frame_uses_compact_json_separators():
    import logging

    raw = serialize_frame({"jsonrpc": "2.0", "id": 1, "result": {"a": [1, 2, 3]}}, "peer", logging.getLogger("test"))
    assert raw == '{"jsonrpc":"2.0","id":1,"result":{"a":[1,2,3]}}'


class _FakeBinaryWS:
    def __init__(self, headers: dict[str, str] | None = None):
        self.headers = headers or {}
        self.sent_bytes: list[bytes] = []
        self.sent_text: list[str] = []

    async def send_bytes(self, data: bytes) -> None:
        self.sent_bytes.append(data)

    async def send_text(self, text: str) -> None:
        self.sent_text.append(text)

    async def receive(self) -> dict:
        return {"type": "websocket.disconnect", "code": 1000}

    async def close(self, code: int = 1000) -> None:
        return None


@pytest.mark.asyncio
async def test_negotiate_wire_compression_is_opt_in():
    assert await _negotiate_wire_compression(_FakeBinaryWS({"x-hermes-wire-compression": "deflate-stream"})) is True
    assert await _negotiate_wire_compression(_FakeBinaryWS({"x-hermes-wire-compression": "gzip, deflate-stream"})) is True
    assert await _negotiate_wire_compression(_FakeBinaryWS({})) is False
    assert await _negotiate_wire_compression(object()) is False


def test_ws_transport_batches_and_compresses_frames_with_sliding_window():
    async def _run():
        ws = _FakeBinaryWS({"x-hermes-wire-compression": "deflate-stream"})
        loop = asyncio.get_running_loop()
        transport = WSTransport(ws, loop, peer="test", deflate_stream=True)
        frames = [
            {"jsonrpc": "2.0", "method": "event", "params": {"type": "message.delta", "session_id": "sess-1", "seq": i, "payload": {"text": f"token-{i} "}}}
            for i in range(1, 25)
        ]
        ok = await transport.write_many_async(frames)
        assert ok is True
        assert not ws.sent_text
        # All 24 frames coalesced into ONE compressed binary WS frame.
        assert len(ws.sent_bytes) == 1
        raw_total = sum(len(json.dumps(f, separators=(",", ":"))) for f in frames)
        assert len(ws.sent_bytes[0]) * 4 < raw_total

        decoder = zlib.decompressobj(-15)
        decoded_text = _decompress_wire_frame(decoder, ws.sent_bytes[0])
        decoded_frames = [json.loads(line) for line in decoded_text.split("\n")]
        assert decoded_frames == frames

    asyncio.run(_run())


def test_decompress_wire_frame_rejects_invalid_tag_and_oversized_payload():
    decoder = zlib.decompressobj(-15)
    with pytest.raises(ValueError, match="unsupported"):
        _decompress_wire_frame(decoder, b"\x02abc")

    enc = zlib.compressobj(9, zlib.DEFLATED, -15)
    bomb = enc.compress(b"A" * (_WS_DECOMPRESS_MAX_BYTES + 1024)) + enc.flush(zlib.Z_SYNC_FLUSH)
    if bomb.endswith(_DEFLATE_SYNC_TAIL):
        bomb = bomb[:-4]
    with pytest.raises(ValueError, match="exceeds limit"):
        _decompress_wire_frame(zlib.decompressobj(-15), b"\x01" + bomb)


def _client_frame(encoder, text: str) -> bytes:
    raw = encoder.compress(text.encode("utf-8")) + encoder.flush(zlib.Z_SYNC_FLUSH)
    return b"\x01" + (raw[:-4] if raw.endswith(_DEFLATE_SYNC_TAIL) else raw)


def _drive_handle_ws(monkeypatch, headers: dict[str, str], inbound: list[dict]) -> _ScriptedWS:
    from tui_gateway import server
    from tui_gateway import ws as ws_mod

    monkeypatch.setattr(server, "_WS_ORPHAN_REAP_GRACE_S", 0)
    socket = _ScriptedWS(headers, inbound)
    asyncio.run(ws_mod.handle_ws(socket))
    return socket


class _ScriptedWS:
    """A Starlette-shaped socket: ``receive`` replays *inbound* ASGI events, then disconnects."""

    def __init__(self, headers: dict[str, str], inbound: list[dict]):
        self.headers = headers
        self.inbound = list(inbound)
        self.accept_headers = None
        self.sent: list[str | bytes] = []

    async def accept(self, subprotocol=None, headers=None):
        self.accept_headers = headers

    async def send_text(self, text: str) -> None:
        self.sent.append(text)

    async def send_bytes(self, data: bytes) -> None:
        self.sent.append(data)

    async def receive_text(self) -> str:
        from tui_gateway import ws as ws_mod

        if not self.inbound:
            raise ws_mod._WebSocketDisconnect()
        return self.inbound.pop(0)["text"]

    async def receive(self) -> dict:
        return self.inbound.pop(0) if self.inbound else {"type": "websocket.disconnect", "code": 1000}

    async def close(self, code: int = 1000, reason: str = "") -> None:
        return None

    def decoded(self) -> list[dict]:
        decoder = zlib.decompressobj(-15)
        out = []
        for frame in self.sent:
            text = _decompress_wire_frame(decoder, frame) if isinstance(frame, bytes) else frame
            out.extend(json.loads(line) for line in text.split("\n") if line)
        return out


def test_handle_ws_compressed_batch_keeps_json_strings_with_unicode_line_separators(monkeypatch):
    """A raw U+2028/U+2029/U+0085 inside a JSON string must not split an NDJSON batch: serde_json and
    ``ensure_ascii=False`` leave them unescaped, and ``str.splitlines`` treats them as line breaks."""
    odd_id = "ping\u2028a\u2029b\x85c"
    encoder = zlib.compressobj(6, zlib.DEFLATED, -15)
    batch = "\n".join(json.dumps({"jsonrpc": "2.0", "id": rid, "method": "gateway.ping", "params": {}},
                                 ensure_ascii=False) for rid in (odd_id, "plain"))
    socket = _drive_handle_ws(monkeypatch, {"x-hermes-wire-compression": "deflate-stream"},
                              [{"type": "websocket.receive", "bytes": _client_frame(encoder, batch)}])
    assert socket.accept_headers == [(b"x-hermes-wire-compression", b"deflate-stream")]
    assert all(isinstance(frame, bytes) for frame in socket.sent)
    frames = socket.decoded()
    assert frames[0]["params"]["type"] == "gateway.ready"
    assert [f["id"] for f in frames[1:]] == [odd_id, "plain"]
    assert all(f["result"] == {"ok": True} for f in frames[1:])


def test_operator_can_refuse_compression_and_the_client_stays_on_text(monkeypatch, tmp_path):
    home = tmp_path / "hermes-home"
    home.mkdir()
    (home / "config.yaml").write_text("dashboard:\n  ws_wire_compression: false\n")
    monkeypatch.setenv("HERMES_HOME", str(home))
    ping = json.dumps({"jsonrpc": "2.0", "id": "p", "method": "gateway.ping", "params": {}})
    socket = _drive_handle_ws(monkeypatch, {"x-hermes-wire-compression": "deflate-stream"},
                              [{"type": "websocket.receive", "text": ping}])
    assert socket.accept_headers is None
    assert all(isinstance(frame, str) for frame in socket.sent)
    assert socket.decoded()[1]["id"] == "p"


@pytest.mark.asyncio
@pytest.mark.parametrize("stage", ["compression-policy", "skin-watcher", "backend-liveness"])
async def test_slow_handshake_does_not_stall_connected_peer(monkeypatch, stage):
    from tui_gateway import ws

    loop = asyncio.get_running_loop()
    slow_started = asyncio.Event()
    slow_release = threading.Event()
    slow_finished = threading.Event()
    first_liveness = threading.Event()
    first_skin = threading.Event()
    peer_reading, pong = asyncio.Event(), asyncio.Event()
    incoming = asyncio.Queue()

    def wait_for_store():
        loop.call_soon_threadsafe(slow_started.set)
        # A bounded failure on beta: the loop cannot send a pong while blocked in this read.
        released = slow_release.wait(5)
        slow_finished.set()
        return released

    def start_liveness():
        if not first_liveness.is_set():
            first_liveness.set()
        elif stage == "backend-liveness":
            wait_for_store()

    def start_skin_watcher():
        if not first_skin.is_set():
            first_skin.set()
        elif stage == "skin-watcher":
            wait_for_store()

    class ConnectedPeer(_ScriptedWS):
        async def receive_text(self):
            peer_reading.set()
            frame = await incoming.get()
            if frame is None:
                raise ws._WebSocketDisconnect()
            return json.dumps(frame)

        async def send_text(self, text):
            frame = json.loads(text)
            if frame.get("id") == "probe":
                pong.set()
            await super().send_text(text)

    monkeypatch.setattr(ws, "_wire_compression_enabled",
                        wait_for_store if stage == "compression-policy" else lambda: True)
    monkeypatch.setattr(ws, "_start_backend_liveness", start_liveness)
    monkeypatch.setattr(ws.server, "_ensure_skin_watcher", start_skin_watcher)
    peer = ConnectedPeer({}, [])
    joining = _ScriptedWS({"x-hermes-wire-compression": "deflate-stream"}, [])
    active = asyncio.create_task(ws.handle_ws(peer))
    newcomer = None
    try:
        await asyncio.wait_for(peer_reading.wait(), 10)
        newcomer = asyncio.create_task(ws.handle_ws(joining))
        await asyncio.wait_for(slow_started.wait(), 10)
        incoming.put_nowait({"jsonrpc": "2.0", "method": "gateway.ping", "id": "probe"})
        await asyncio.wait_for(pong.wait(), 5)
        assert not slow_finished.is_set()
    finally:
        slow_release.set()
        incoming.put_nowait(None)
        await asyncio.wait_for(asyncio.gather(active, *([newcomer] if newcomer else [])), 10)
    assert joining.accept_headers == [(b"x-hermes-wire-compression", b"deflate-stream")]


def test_handle_ws_without_the_header_stays_on_text_frames(monkeypatch):
    ping = json.dumps({"jsonrpc": "2.0", "id": "p\u2028q", "method": "gateway.ping", "params": {}}, ensure_ascii=False)
    socket = _drive_handle_ws(monkeypatch, {}, [{"type": "websocket.receive", "text": ping}])
    assert socket.accept_headers is None
    assert all(isinstance(frame, str) for frame in socket.sent)
    frames = socket.decoded()
    assert frames[0]["params"]["type"] == "gateway.ready"
    assert frames[1] == {"jsonrpc": "2.0", "result": {"ok": True}, "id": "p\u2028q"}


def test_handle_ws_drops_a_peer_whose_compressed_stream_is_corrupt(monkeypatch):
    encoder = zlib.compressobj(6, zlib.DEFLATED, -15)
    good = _client_frame(encoder, json.dumps({"jsonrpc": "2.0", "id": "a", "method": "gateway.ping", "params": {}}))
    socket = _drive_handle_ws(monkeypatch, {"x-hermes-wire-compression": "deflate-stream"}, [
        {"type": "websocket.receive", "bytes": good},
        {"type": "websocket.receive", "bytes": b"\x01\xff\xff\xff\xff"},
        {"type": "websocket.receive", "bytes": good},  # never read: the connection already ended
    ])
    ids = [f.get("id") for f in socket.decoded()[1:]]
    assert ids == ["a"]
    assert len(socket.inbound) == 1


def test_decompress_wire_frame_rejects_a_finished_stream():
    enc = zlib.compressobj(6, zlib.DEFLATED, -15)
    final = enc.compress(b'{"a":1}') + enc.flush(zlib.Z_FINISH)
    with pytest.raises(ValueError, match="ended"):
        _decompress_wire_frame(zlib.decompressobj(-15), b"\x01" + final)


def test_compact_list_row_drops_redundant_fields_but_preserves_display_fallbacks():
    titled = _compact_list_row({
        "session_id": "s1",
        "id": "s1",
        "resolved_id": "s1",
        "title": "Fix wire bytes",
        "preview": "Long prompt preview text",
        "last_reply": "Long reply text",
        "cwd": "/home/user/repo",
        "workspace": "/home/user/repo",
        "git_branch": "main",
        "running": False,
        "pinned": False,
        "archived": False,
        "unread": False,
        "project": None,
        "last_active_at": 1700000000.0,
    })
    assert titled == {
        "session_id": "s1",
        "title": "Fix wire bytes",
        "running": False,
        "last_active_at": 1700000000.0,
        "unread": False,
    }

    untitled = _compact_list_row({
        "session_id": "s2",
        "resolved_id": "s2-tip",
        "title": "",
        "preview": "First user prompt",
        "running": True,
        "pinned": True,
        "unread": True,
        "project": {"id": "p_1", "name": "Core", "color": "#4f9dff"},
    })
    assert untitled["preview"] == "First user prompt"
    assert untitled["resolved_id"] == "s2-tip"
    assert untitled["pinned"] is True
    assert untitled["project"]["id"] == "p_1"


def test_wire_etag_is_deterministic_and_sensitive_to_changes():
    e1 = _wire_etag({"b": 2, "a": 1})
    e2 = _wire_etag({"a": 1, "b": 2})
    e3 = _wire_etag({"a": 1, "b": 3})
    assert len(e1) == 16
    assert e1 == e2
    assert e1 != e3


def test_display_only_tool_rows_keep_exactly_what_the_artifact_scan_reads():
    """``display_only`` resumes keep every raw row; a tool result shrinks to its MEDIA: lines, or to
    ``{"ok":false}`` for a failed result (the GPUI artifact panel drops failed deliverables)."""
    noisy = "noisy log line\n" * 50
    media = _artifact_scan_row({"role": "tool", "tool_call_id": "t1", "content": noisy + "  MEDIA:/srv/out.png\nmore"})
    assert media == {"role": "tool", "tool_call_id": "t1", "content": "  MEDIA:/srv/out.png"}
    failed = _artifact_scan_row({"role": "tool", "content": json.dumps({"ok": False, "error": "x" * 4000})})
    assert json.loads(failed["content"]) == {"ok": False}
    ok = _artifact_scan_row({"role": "tool", "content": json.dumps({"ok": True, "data": "y" * 4000})})
    assert ok["content"] == ""
    # NaN is not JSON to serde_json, so the client would not read this as a failure either.
    assert _artifact_scan_row({"role": "tool", "content": '{"ok": false, "v": NaN}'})["content"] == ""
    # A raw U+2028 must not split a MEDIA line (the client splits on LF only).
    assert _artifact_scan_row({"role": "tool", "content": "MEDIA:/a\u2028b.png"})["content"] == "MEDIA:/a\u2028b.png"
    # Non-tool rows and structured (list) tool content pass through untouched.
    assistant = {"role": "assistant", "content": "```py\nx\n```", "tool_calls": [{"id": "t1"}]}
    assert _artifact_scan_row(assistant) is assistant
    parts = {"role": "tool", "content": [{"type": "text", "text": "MEDIA:/c.png"}]}
    assert _artifact_scan_row(parts) == parts


def _http(app, *, accept_encoding: str = "gzip") -> list[dict]:
    from hermes_cli.web_server import _JsonGZipMiddleware

    sent: list[dict] = []

    async def receive():
        return {"type": "http.request", "body": b""}

    async def send(message):
        sent.append(message)

    scope = {"type": "http", "method": "GET", "path": "/api/x",
             "headers": [(b"accept-encoding", accept_encoding.encode())]}
    asyncio.run(_JsonGZipMiddleware(app)(scope, receive, send))
    return sent


def _one_shot(content_type: bytes, body: bytes, status: int = 200):
    async def app(scope, receive, send):
        await send({"type": "http.response.start", "status": status,
                    "headers": [(b"content-type", content_type), (b"content-length", str(len(body)).encode())]})
        await send({"type": "http.response.body", "body": body})
    return app


def test_json_gzip_middleware_compresses_one_shot_json_only():
    payload = b'{"data":"' + b"x" * 4096 + b'"}'
    start, body = _http(_one_shot(b"application/json", payload))
    headers = dict(start["headers"])
    assert headers[b"content-encoding"] == b"gzip"
    assert headers[b"content-length"] == str(len(body["body"])).encode()
    assert b"Accept-Encoding" in headers[b"vary"]
    assert gzip.decompress(body["body"]) == payload

    # A download keeps its bytes and its Content-Length; a client that did not ask gets identity.
    for app, accept in ((_one_shot(b"application/pdf", payload), "gzip"), (_one_shot(b"application/json", payload), "identity"),
                        (_one_shot(b"application/json", b'{"ok":true}'), "gzip"),
                        (_one_shot(b"application/json", payload, status=206), "gzip")):
        start, body = _http(app, accept_encoding=accept)
        assert b"content-encoding" not in dict(start["headers"])
        assert dict(start["headers"])[b"content-length"] == str(len(body["body"])).encode()
        assert body["body"] in (payload, b'{"ok":true}')


def test_json_gzip_middleware_never_touches_streamed_bodies():
    async def stream(scope, receive, send):
        await send({"type": "http.response.start", "status": 200, "headers": [(b"content-type", b"application/json")]})
        await send({"type": "http.response.body", "body": b"x" * 4096, "more_body": True})
        await send({"type": "http.response.body", "body": b"tail", "more_body": False})

    messages = _http(stream)
    assert b"content-encoding" not in dict(messages[0]["headers"])
    assert [m.get("body") for m in messages[1:]] == [b"x" * 4096, b"tail"]
