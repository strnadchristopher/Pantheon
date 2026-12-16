"""Tests for streaming speculative read-only tool prefetch (agent/tool_prefetch.py)."""

from __future__ import annotations

import json
import threading
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from agent.chat_completion_helpers_tool_calls import _ToolCallAccumulator
from agent.codex_runtime import _consume_codex_event_stream
from agent.tool_prefetch import (
    PREFETCH_SAFE_TOOLS,
    begin_stream_prefetch,
    clear_tool_prefetch,
    take_prefetched_tool_result,
)


def _fake_agent(valid_tools=None, task_id="task-1"):
    return SimpleNamespace(
        _interrupt_requested=False,
        _current_task_id=task_id,
        session_id=task_id,
        _current_turn_id="turn-1",
        _current_api_request_id="req-1",
        valid_tool_names=set(valid_tools) if valid_tools is not None else set(PREFETCH_SAFE_TOOLS) | {"write_file", "terminal"},
        enabled_toolsets=["file", "web", "terminal"],
        disabled_toolsets=None,
    )


def test_accumulator_pop_completed_calls_emits_once_on_balanced_json():
    acc = _ToolCallAccumulator()

    def _delta(idx, cid=None, name=None, args=None):
        return SimpleNamespace(index=idx, id=cid, function=SimpleNamespace(name=name, arguments=args))

    acc.feed(_delta(0, cid="call_0", name="read_file", args='{"path":'))
    assert acc.pop_completed_calls() == []

    acc.feed(_delta(0, args='"a.py"}'))
    assert acc.pop_completed_calls() == [("call_0", "read_file", '{"path":"a.py"}')]
    # Idempotent: already emitted
    assert acc.pop_completed_calls() == []

    acc.feed(_delta(1, cid="call_1", name="search_files", args='{"pattern":"foo"}'))
    assert acc.pop_completed_calls() == [("call_1", "search_files", '{"pattern":"foo"}')]


def test_prefix_purity_barrier_blocks_reads_after_mutation():
    agent = _fake_agent()
    calls = []

    def _fake_handle(name, args, task_id, **_kw):
        calls.append((name, args["path"]))
        return json.dumps({"content": f"data:{args['path']}"})

    with (
        patch("agent.tool_prefetch._hooks_or_middleware_active", return_value=False),
        patch("tools.calls.handle_function_call", side_effect=_fake_handle),
    ):
        pf = begin_stream_prefetch(agent)
        assert pf is not None
        assert pf.on_tool_call_ready("read_file", '{"path": "before.py"}', call_id="c1") is True
        # Mutation poisons any later prefetch in the same stream.
        assert pf.on_tool_call_ready("write_file", '{"path": "before.py", "content": "new"}', call_id="c2") is False
        assert pf.on_tool_call_ready("read_file", '{"path": "before.py"}', call_id="c3") is False

        hit1, res1 = take_prefetched_tool_result(agent, "read_file", {"path": "before.py"}, "task-1")
        assert hit1 is True
        assert json.loads(res1)["content"] == "data:before.py"

        # Second read was never prefetched (barrier held).
        hit2, res2 = take_prefetched_tool_result(agent, "read_file", {"path": "before.py"}, "task-1")
        assert hit2 is False and res2 is None
        assert calls == [("read_file", "before.py")]
        clear_tool_prefetch(agent)


def test_hooks_or_flag_disable_prefetch():
    agent = _fake_agent()
    with patch("agent.tool_prefetch._hooks_or_middleware_active", return_value=True):
        assert begin_stream_prefetch(agent) is None

    agent._tool_prefetch_disabled = True
    with patch("agent.tool_prefetch._hooks_or_middleware_active", return_value=False):
        assert begin_stream_prefetch(agent) is None


def test_mismatch_task_id_or_args_and_duplicate_calls():
    agent = _fake_agent()
    counter = 0
    lock = threading.Lock()

    def _fake_handle(name, args, task_id, **_kw):
        nonlocal counter
        with lock:
            counter += 1
            n = counter
        return f"res-{n}-{args['path']}"

    with (
        patch("agent.tool_prefetch._hooks_or_middleware_active", return_value=False),
        patch("tools.calls.handle_function_call", side_effect=_fake_handle),
    ):
        pf = begin_stream_prefetch(agent)
        assert pf is not None
        assert pf.on_tool_call_ready("read_file", '{"path": "x.py"}', call_id="c1") is True
        assert pf.on_tool_call_ready("read_file", '{"path": "x.py"}', call_id="c2") is True

        # Wrong task_id or wrong args never consume.
        assert take_prefetched_tool_result(agent, "read_file", {"path": "x.py"}, "other-task") == (False, None)
        assert take_prefetched_tool_result(agent, "read_file", {"path": "y.py"}, "task-1") == (False, None)

        hit1, r1 = take_prefetched_tool_result(agent, "read_file", {"path": "x.py"}, "task-1")
        hit2, r2 = take_prefetched_tool_result(agent, "read_file", {"path": "x.py"}, "task-1")
        hit3, r3 = take_prefetched_tool_result(agent, "read_file", {"path": "x.py"}, "task-1")
        assert hit1 is True and hit2 is True and hit3 is False and r3 is None
        assert {r1, r2} == {"res-1-x.py", "res-2-x.py"}
        clear_tool_prefetch(agent)


def test_prefetched_exception_propagates_on_harvest():
    agent = _fake_agent()

    def _boom(*_a, **_kw):
        raise ValueError("disk read failed")

    with (
        patch("agent.tool_prefetch._hooks_or_middleware_active", return_value=False),
        patch("tools.calls.handle_function_call", side_effect=_boom),
    ):
        pf = begin_stream_prefetch(agent)
        assert pf is not None
        assert pf.on_tool_call_ready("read_file", '{"path": "missing.py"}') is True
        with pytest.raises(ValueError, match="disk read failed"):
            take_prefetched_tool_result(agent, "read_file", {"path": "missing.py"}, "task-1")
        clear_tool_prefetch(agent)


def test_codex_stream_triggers_tool_call_done_before_terminal_frame():
    seen = []
    events = [
        SimpleNamespace(
            type="response.output_item.done",
            output_index=0,
            item=SimpleNamespace(
                type="function_call",
                id="fc_1",
                call_id="call_1",
                name="read_file",
                arguments='{"path":"a.py"}',
            ),
        ),
        SimpleNamespace(
            type="response.completed",
            response=SimpleNamespace(id="resp_1", status="completed", usage=None, service_tier=None),
        ),
    ]
    _consume_codex_event_stream(
        iter(events),
        model="gpt-5",
        on_tool_call_done=lambda name, args, cid: seen.append((name, args, cid)),
    )
    assert seen == [("read_file", '{"path":"a.py"}', "call_1")]


def test_end_to_end_streaming_prefetch_overlaps_tool_latency_with_stream(tmp_path):
    """End-to-end real SSE streaming AIAgent turn: read_file calls execute while later tool calls stream."""
    import http.server
    from run_agent import AIAgent
    from tools import calls as call_path

    files = []
    for i in range(3):
        f = tmp_path / f"f{i}.txt"
        f.write_text(f"hello-{i}\n", encoding="utf-8")
        files.append(str(f))

    call_0_started = threading.Event()
    call_0_finished = threading.Event()
    call_count = {"n": 0}
    real_handle = call_path.handle_function_call

    def _tracked_read_handle(name, args, task_id, **kw):
        if name == "read_file":
            call_count["n"] += 1
            if args["path"] == files[0]:
                call_0_started.set()
            res = json.dumps({"content": f"content:{args['path']}"})
            if args["path"] == files[0]:
                call_0_finished.set()
            return res
        return real_handle(name, args, task_id, **kw)

    overlap_proven = {"yes": False}

    class _SSEHandler(http.server.BaseHTTPRequestHandler):
        def log_message(self, format, *args):
            pass

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(length) or b"{}")
            has_tool_result = any(m.get("role") == "tool" for m in body.get("messages", []))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            if not has_tool_result:
                for idx, path in enumerate(files):
                    chunk = {
                        "id": "chatcmpl-1",
                        "object": "chat.completion.chunk",
                        "model": "stub-model",
                        "choices": [{
                            "index": 0,
                            "finish_reason": None,
                            "delta": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "index": idx,
                                    "id": f"call_{idx}",
                                    "type": "function",
                                    "function": {"name": "read_file", "arguments": json.dumps({"path": path})},
                                }],
                            },
                        }],
                    }
                    self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
                    self.wfile.flush()
                    if idx == 0:
                        # Proves deterministically (no sleeps) that call_0 started AND finished
                        # on a background worker BEFORE the server even sent call_1 or [DONE].
                        overlap_proven["yes"] = call_0_started.wait(timeout=5.0) and call_0_finished.wait(timeout=5.0)
                done_chunk = {
                    "id": "chatcmpl-1",
                    "object": "chat.completion.chunk",
                    "model": "stub-model",
                    "choices": [{"index": 0, "finish_reason": "tool_calls", "delta": {}}],
                    "usage": {"prompt_tokens": 20, "completion_tokens": 30, "total_tokens": 50},
                }
                self.wfile.write(f"data: {json.dumps(done_chunk)}\n\ndata: [DONE]\n\n".encode())
                self.wfile.flush()
                return

            final_chunk = {
                "id": "chatcmpl-2",
                "object": "chat.completion.chunk",
                "model": "stub-model",
                "choices": [{"index": 0, "finish_reason": None, "delta": {"role": "assistant", "content": "All files read."}}],
            }
            stop_chunk = {
                "id": "chatcmpl-2",
                "object": "chat.completion.chunk",
                "model": "stub-model",
                "choices": [{"index": 0, "finish_reason": "stop", "delta": {}}],
                "usage": {"prompt_tokens": 40, "completion_tokens": 5, "total_tokens": 45},
            }
            self.wfile.write(f"data: {json.dumps(final_chunk)}\n\ndata: {json.dumps(stop_chunk)}\n\ndata: [DONE]\n\n".encode())
            self.wfile.flush()

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _SSEHandler)
    port = server.server_address[1]
    srv_thread = threading.Thread(target=server.serve_forever, daemon=True)
    srv_thread.start()

    agent = AIAgent(
        api_key="stub-key",
        base_url=f"http://127.0.0.1:{port}/v1",
        provider="openrouter",
        model="stub-model",
        quiet_mode=True,
        skip_context_files=True,
        skip_memory=True,
        enabled_toolsets=["file"],
        stream_delta_callback=lambda _d: None,
    )
    try:
        with patch("tools.calls.handle_function_call", side_effect=_tracked_read_handle):
            result = agent.run_conversation("Read the 3 files")
        assert result["final_response"] == "All files read."
        # Every tool ran ONCE (no double execution on harvest!).
        assert call_count["n"] == 3
        assert overlap_proven["yes"] is True
    finally:
        agent.close()
        server.shutdown()
        server.server_close()


def test_post_tool_call_hook_fires_on_harvest_only_and_pre_hook_disables_prefetch():
    from agent.tool_prefetch import dispatch_registry_tool

    agent = _fake_agent()
    emitted = []

    def _fake_has_hook(name):
        return name == "post_tool_call"

    with (
        patch("hermes_cli.plugins.has_hook", side_effect=_fake_has_hook),
        patch("hermes_cli.plugins.has_middleware", return_value=False),
        patch("tools.calls.handle_function_call", return_value='{"ok": true}') as mock_call,
        patch("tools.calls._emit_post_tool_call_hook", side_effect=lambda **kw: emitted.append(kw)),
    ):
        prefetcher = begin_stream_prefetch(agent)
        assert prefetcher is not None
        assert prefetcher.on_tool_call_ready("read_file", '{"path": "a.py"}', "c1") is True
        # Before harvest, post_tool_call was suppressed during speculation.
        res = dispatch_registry_tool(
            agent, "read_file", {"path": "a.py"}, "task-1", suppress_post_hook=False, tool_call_id="c1"
        )
        assert res == '{"ok": true}'
        assert mock_call.call_count == 1
        assert len(emitted) == 1
        assert emitted[0]["function_name"] == "read_file"
        assert emitted[0]["tool_call_id"] == "c1"
        clear_tool_prefetch(agent)

    # pre_tool_call still fails closed so argument rewriting / blocking hooks are never bypassed.
    with (
        patch("hermes_cli.plugins.has_hook", side_effect=lambda name: name == "pre_tool_call"),
        patch("hermes_cli.plugins.has_middleware", return_value=False),
    ):
        assert begin_stream_prefetch(agent) is None
