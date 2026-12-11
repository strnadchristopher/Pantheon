"""Tests for wire-bytes optimizations: WS deflate-stream compression, compact JSON,
display-only/incremental resume helpers, compact session.list rows, ETag helpers,
and SSE-safe HTTP gzip middleware."""
from __future__ import annotations

import asyncio
import gzip
import json
import zlib

import pytest

from gateway.session_controls import _compact_list_row, _slice_after_row_id, _wire_etag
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


def test_negotiate_wire_compression_is_opt_in():
    assert _negotiate_wire_compression(_FakeBinaryWS({"x-hermes-wire-compression": "deflate-stream"})) is True
    assert _negotiate_wire_compression(_FakeBinaryWS({"x-hermes-wire-compression": "gzip, deflate-stream"})) is True
    assert _negotiate_wire_compression(_FakeBinaryWS({})) is False
    assert _negotiate_wire_compression(object()) is False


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
        decoded_frames = [json.loads(line) for line in decoded_text.splitlines()]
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


def test_slice_after_row_id_incremental_and_fallback_on_missing():
    rows = [{"row_id": 10, "text": "a"}, {"row_id": 11, "text": "b"}, {"row_id": 12, "text": "c"}]
    assert _slice_after_row_id(rows, 11) == ([{"row_id": 12, "text": "c"}], True)
    assert _slice_after_row_id(rows, 12) == ([], True)
    assert _slice_after_row_id(rows, 999) == (rows, False)


def test_wire_etag_is_deterministic_and_sensitive_to_changes():
    e1 = _wire_etag({"b": 2, "a": 1})
    e2 = _wire_etag({"a": 1, "b": 2})
    e3 = _wire_etag({"a": 1, "b": 3})
    assert len(e1) == 16
    assert e1 == e2
    assert e1 != e3


def test_history_to_messages_preserves_row_id_deliverables_and_media_lines():
    from tui_gateway import server

    history = [
        {
            "role": "assistant",
            "content": "",
            "tool_calls": [
                {"id": "tc1", "function": {"name": "terminal", "arguments": '{"command":"ls"}'}},
                {"id": "tc2", "function": {"name": "deliverable", "arguments": '{"id":"m1","label":"Metric","value":10}'}},
            ],
        },
        {
            "role": "tool",
            "_row_id": 41,
            "tool_call_id": "tc1",
            "tool_name": "terminal",
            "content": "noisy log line\n" * 50 + "MEDIA:/tmp/out.png\nmore noise",
        },
        {
            "role": "tool",
            "_row_id": 42,
            "tool_call_id": "tc2",
            "tool_name": "deliverable",
            "content": '{"ok":true}',
        },
    ]
    projected = server._history_to_messages(history)  # ty: ignore[missing-attribute]
    assert len(projected) == 2
    assert projected[0]["row_id"] == 41
    assert projected[0]["content"] == "MEDIA:/tmp/out.png"
    assert projected[1]["row_id"] == 42
    assert projected[1]["content"] == '{"ok":true}'


def test_sse_safe_gzip_middleware_compresses_json_and_skips_sse():
    from hermes_cli.web_server import _SseSafeGZipMiddleware

    async def fake_app(scope, receive, send):
        body = (b'{"data":"' + b"x" * 1024 + b'"}')
        ctype = b"text/event-stream" if scope["path"].endswith("/events") else b"application/json"
        await send({"type": "http.response.start", "status": 200, "headers": [(b"content-type", ctype)]})
        await send({"type": "http.response.body", "body": body})

    mw = _SseSafeGZipMiddleware(fake_app, minimum_size=256, compresslevel=6)

    async def call(path: str, accept: str):
        sent = []

        async def receive():
            return {"type": "http.request", "body": b""}

        async def send(msg):
            sent.append(msg)

        scope = {
            "type": "http",
            "method": "GET",
            "path": path,
            "headers": [(b"accept-encoding", b"gzip"), (b"accept", accept.encode())],
        }
        await mw(scope, receive, send)
        return sent

    json_msgs = asyncio.run(call("/api/test", "application/json"))
    headers = {k.lower(): v for k, v in json_msgs[0]["headers"]}
    assert headers.get(b"content-encoding") == b"gzip"
    compressed_body = b"".join(m.get("body", b"") for m in json_msgs[1:])
    assert len(compressed_body) < 100
    assert gzip.decompress(compressed_body).startswith(b'{"data":"')

    sse_msgs = asyncio.run(call("/api/events", "text/event-stream"))
    sse_headers = {k.lower(): v for k, v in sse_msgs[0]["headers"]}
    assert b"content-encoding" not in sse_headers
