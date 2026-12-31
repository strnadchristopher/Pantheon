"""The real gateway from this tree, in an isolated home, with local fakes for every model.

Run by ``real_pair_acceptance.py`` (never by hand against a real home). It starts, in one process:

- a fake OpenAI-compatible chat model on 127.0.0.1 that streams a short reply and records every
  request it receives (``model-calls.jsonl``), so the journey can check what the agent was sent;
- a fake helper model behind ``agent.helper_model.set_backend`` that answers the router and the
  enhancer from the message text and ``helper.json`` and records every call (``helper-calls.jsonl``);
- the canonical gateway (``gateway.run.start_gateway``, sessions only), unmodified, with only the
  subscription edges replaced: quota, the catalog, and the per-route runtime, which points every
  route at the fake model. No CLI login, subscription, key or network service is ever contacted.

Usage: real_pair_backend.py CONTROL_DIR   (HERMES_HOME and HOME must already point inside it)
"""
from __future__ import annotations

import asyncio
import json
import os
import re
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

def control_dir() -> Path:
    """The run's control directory (argv[1]): the fakes' state and every record."""
    return Path(sys.argv[1]).resolve()


def hermes_home() -> Path:
    return Path(os.environ["HERMES_HOME"]).resolve()


_LOCK = threading.Lock()

CATALOG = {
    "claude-max": ["claude-opus-5-5[1m]", "claude-sonnet-5-5[1m]", "claude-fable-5-2", "claude-haiku-5-5[1m]"],
    "claude-1": ["claude-opus-5-5[1m]", "claude-sonnet-5-5[1m]", "claude-haiku-5-5[1m]"],
    "claude-2": ["claude-opus-5-5[1m]", "claude-sonnet-5-5[1m]", "claude-haiku-5-5[1m]"],
    "fork-openai": ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6-luna"],
}


def record(name: str, entry: dict) -> None:
    with _LOCK, (control_dir() / name).open("a", encoding="utf-8") as handle:
        handle.write(json.dumps({"at": time.time(), **entry}) + "\n")


def control(name: str, default):
    try:
        return json.loads((control_dir() / name).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


# ── the fake chat model ─────────────────────────────────────────────────────────────────────


def _text(content) -> str:
    if isinstance(content, list):
        return "".join(part.get("text", "") for part in content if isinstance(part, dict))
    return content if isinstance(content, str) else ""


def _typed(user: str) -> str:
    """The user's words without a leading ``<project>`` block."""
    return re.sub(r"\A<project>.*?</project>\s*", "", user, flags=re.DOTALL).strip()


class Model(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):
        pass

    def _json(self, status: int, body: dict) -> None:
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path.rstrip("/").endswith("/models"):
            ids = sorted({m for models in CATALOG.values() for m in models})
            return self._json(200, {"object": "list", "data": [{"id": m, "object": "model"} for m in ids]})
        return self._json(404, {"error": {"message": "not found"}})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        messages = body.get("messages") or []
        system = next((_text(m.get("content")) for m in messages if m.get("role") == "system"), "")
        users = [_text(m.get("content")) for m in messages if m.get("role") == "user"]
        last = users[-1] if users else ""
        title = "response_format" in body or '{"title"' in system
        record("model-calls.jsonl", {"kind": "title" if title else "chat", "model": body.get("model"),
                                     "project_rule": bool(re.search(r'belongs to the user\'s "', system)),
                                     "stream": bool(body.get("stream")), "last_user": last,
                                     "users": users, "system_chars": len(system)})
        if title:
            # A model that ignores the "leave the project out" rule and leads with the project name,
            # so the backend's own guard (``strip_project_prefix``) is what keeps it out of the title.
            project = re.search(r'belongs to the user\'s "([^"]+)" project', system)
            words = [w for w in _typed(last.split("<message>")[-1].split("</message>")[0]).split()
                     if not (project and w.strip(".,").casefold() == project.group(1).casefold())]
            name = " ".join(words[:9]).strip(" .?!,") or "Untitled"
            text = json.dumps({"title": f"{project.group(1)}: {name}" if project else name})
            return self._complete(body, text)
        typed = _typed(last)
        settings = control("model.json", {})
        if isinstance(settings, list):  # one script a turn: the first whose ``when`` is in the typed text
            settings = next((rule for rule in settings if rule["when"] in typed), {})
        delay = float(settings.get("delay", 0.0))
        if "take your time" in typed.casefold():
            delay = max(delay, float(settings.get("slow_delay", 8.0)))
        reply = f"Fake model ({body.get('model')}) heard: {typed[:80]}"
        # A scripted reply (``model.json`` ``reply``), streamed in ``chunk`` -character deltas when set.
        if settings.get("reply"):
            reply = settings["reply"]
        # Scripted tool calls (``model.json`` ``calls``: ``[[name, arguments], ...]``), one a step, then the reply.
        done = []
        for message in reversed(messages):
            if message.get("role") == "user":
                break
            if message.get("role") == "tool":
                done.insert(0, _text(message.get("content")))
        # With ``when``, only the turn whose typed text holds it makes them.
        calls = (settings.get("calls") or []) if settings.get("when", "") in typed else []
        if len(done) < len(calls) and body.get("stream"):
            return self._call(body, *calls[len(done)], len(done))
        if done:
            record("model-calls.jsonl", {"kind": "tools", "last_user": last, "results": done})
            made = re.search(r'"report": "([^"]+)"', done[-1].replace('\\"', '"'))
            reply = reply.replace("{report}", made.group(1) if made else "")
        return self._complete(body, reply, delay, int(settings.get("chunk") or 0))

    def _call(self, body: dict, name: str, arguments: dict, index: int) -> None:
        """Stream one tool call; a tool the request only lists in its catalog goes through ``tool_call``."""
        offered = {(tool.get("function") or {}).get("name") for tool in body.get("tools") or []}
        if name not in offered and "tool_call" in offered:
            name, arguments = "tool_call", {"calls": [{"name": name, "arguments": arguments}]}
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        call = {"index": 0, "id": f"call-{time.time_ns()}-{index}", "type": "function",
                "function": {"name": name, "arguments": json.dumps(arguments)}}
        for delta, finish in (({"role": "assistant", "content": None, "tool_calls": [call]}, None), ({}, "tool_calls")):
            payload = {"id": "fake-1", "object": "chat.completion.chunk", "created": int(time.time()),
                       "model": body.get("model") or "fake",
                       "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
            self.wfile.write(f"data: {json.dumps(payload)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()
        self.close_connection = True

    def _complete(self, body: dict, text: str, delay: float = 0.0, chunk_chars: int = 0) -> None:
        created, model = int(time.time()), body.get("model") or "fake"
        usage = {"prompt_tokens": 10, "completion_tokens": max(1, len(text) // 4), "total_tokens": 10 + len(text) // 4}
        if not body.get("stream"):
            time.sleep(delay)
            return self._json(200, {"id": "fake-1", "object": "chat.completion", "created": created, "model": model,
                                    "choices": [{"index": 0, "finish_reason": "stop",
                                                 "message": {"role": "assistant", "content": text}}],
                                    "usage": usage})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "close")
        self.end_headers()
        words = ([text[i:i + chunk_chars] for i in range(0, len(text), chunk_chars)] if chunk_chars
                 else re.findall(r"\S+\s*", text))
        pause = (delay / max(1, len(words))) if delay else 0.04

        def chunk(delta, finish=None, extra=None):
            payload = {"id": "fake-1", "object": "chat.completion.chunk", "created": created, "model": model,
                       "choices": [{"index": 0, "delta": delta, "finish_reason": finish}], **(extra or {})}
            self.wfile.write(f"data: {json.dumps(payload)}\n\n".encode())
            self.wfile.flush()

        try:
            chunk({"role": "assistant", "content": ""})
            for word in words:
                time.sleep(pause)
                chunk({"content": word})
            chunk({}, "stop")
            self.wfile.write(b"data: " + json.dumps({"id": "fake-1", "object": "chat.completion.chunk",
                                                      "created": created, "model": model, "choices": [],
                                                      "usage": usage}).encode() + b"\n\n")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except OSError:
            pass
        self.close_connection = True


# ── the fake helper model ───────────────────────────────────────────────────────────────────


def _message(prompt: str) -> str:
    match = re.search(r"<message>\n(.*)\n</message>", prompt, re.DOTALL)
    return match.group(1) if match else prompt


def helper(route, model, config, messages, max_tokens):
    """Router and enhancer answers, and no guess at the next message. ``helper.json`` can force ``route``/``enhance`` answers, a ``delay`` or ``fail``."""
    from agent import next_prompt, prompt_enhancer
    kinds = {prompt_enhancer.SYSTEM_PROMPT: "enhance", next_prompt.SYSTEM_PROMPT: "suggest"}
    kind = kinds.get(messages[0]["content"], "route")
    prompt = messages[-1]["content"]
    text = _message(prompt)
    record("helper-calls.jsonl", {"kind": kind, "route": route, "model": model, "message": text})
    settings = control("helper.json", {})
    delay = float(settings.get("delay", 0.0))
    if "slow helper" in text.casefold():
        delay = max(delay, 6.0)
    if delay:
        time.sleep(delay)
    if settings.get("fail"):
        raise RuntimeError("fake helper is down")
    if kind == "suggest":
        return "NONE"
    if kind == "route":
        if "route" in settings:
            return json.dumps(settings["route"])
        lowered = text.casefold()
        known = re.findall(r"^- ([^:\n]+)", prompt.split("Repos in the user's dev folders:")[0], re.MULTILINE)
        project = {"match": "none", "name": ""}
        for name in known:
            if name.casefold() in lowered:
                project = {"match": "existing", "name": name}
        if project["match"] == "none" and "gimme" in lowered:
            project = {"match": "new", "name": "gimme"}
        if text.rstrip().endswith("?") or lowered.startswith("what "):
            return json.dumps({"tier": "quick", "reason": "Quick factual question", "project": project})
        if "architecture" in lowered:
            return json.dumps({"tier": "hard", "reason": "Architecture across many files", "project": project})
        return json.dumps({"tier": "everyday", "reason": "Scoped feature work in an app", "project": project})
    if "enhance" in settings:
        return json.dumps(settings["enhance"])
    if text.casefold().startswith("fix "):
        return json.dumps({"prompt": text[0].upper() + text[1:] + ", and add a test that proves it stays fixed"})
    return json.dumps({"keep": True})


# ── subscription edges ──────────────────────────────────────────────────────────────────────


def install_fakes(port: int) -> None:
    from agent import helper_model
    from hermes_cli import fork_subscriptions as subscriptions

    def summary(config, *, refresh=False, wait=False):
        now = time.time()
        rows = [subscriptions._row(key, now, subscriptions._window(used), subscriptions._window(20))
                for key, used in (("claude-max", 10), ("claude-1", 30), ("claude-2", 40))]
        rows.append(subscriptions._row(subscriptions.CODEX, now, subscriptions.UNSUPPORTED, subscriptions._window(50)))
        return subscriptions.QuotaSummary(subscriptions._with_age(
            {"enabled": True, "ttl_s": subscriptions.TTL, "accounts": rows}, now), subscriptions.bindings(config))

    def pinned_runtime(provider, config, model):
        if provider not in subscriptions.ROUTES:
            return None
        if not subscriptions.bindings(config).enabled:
            raise ValueError("Fork subscription routing is disabled")
        record("runtime-calls.jsonl", {"provider": provider, "model": model})
        return {"provider": "custom", "requested_provider": provider, "api_mode": "chat_completions",
                "base_url": f"http://127.0.0.1:{port}/v1", "api_key": "real-pair-fake-key"}

    def never(*args, **kwargs):
        raise ValueError("the real-pair run never contacts a subscription login")

    fakes = {
        "summary": summary, "pinned_runtime": pinned_runtime, "_claude_profile": never, "_codex": never,
        # Seat directories are named after their seat (``write_home``).
        "_claude_models": lambda seat: list(CATALOG.get(seat.directory.name, [])) if seat else [],
        "_codex_models": lambda bound: list(CATALOG["fork-openai"]) if bound.openai_sha256 else [],
        "_local_models": lambda bound: {},
    }
    for name, fake in fakes.items():  # the subscription edges only; the gateway itself is untouched
        setattr(subscriptions, name, fake)
    helper_model.set_backend(helper)


def hold_turn_store() -> None:
    """While ``hold-store.json`` holds text a new turn's message contains, that turn waits before storing it."""
    from agent import turn_context
    store = turn_context._persist_turn_start

    def held(agent, messages, *args, **kwargs):
        said = next((_text(m.get("content")) for m in reversed(messages) if m.get("role") == "user"), "")
        deadline = time.monotonic() + 120
        while (text := control("hold-store.json", "")) and text in said and time.monotonic() < deadline:
            time.sleep(0.1)
        return store(agent, messages, *args, **kwargs)

    turn_context._persist_turn_start = held


def stall_boards() -> None:
    """While ``boards.json`` holds "stall", GenUI board reads are accepted and never answered; "refuse"
    answers 500. The gateway serves everything else. Only for a home whose ``genui.json`` asks for it."""
    if not control("genui.json", False):
        return
    from starlette.responses import JSONResponse
    from hermes_cli.web_server import app

    class Boards:
        def __init__(self, inner):
            self.inner = inner

        async def __call__(self, scope, receive, send):
            if scope["type"] == "http" and "/hermes-genui/blocks/" in scope["path"]:
                record("board-reads.jsonl", {"path": scope["path"], "mode": control("boards.json", None)})
                while control("boards.json", None) == "stall":
                    await asyncio.sleep(0.2)
                if control("boards.json", None) == "refuse":
                    return await JSONResponse({"error": "refused"}, status_code=500)(scope, receive, send)
            await self.inner(scope, receive, send)

    app.add_middleware(Boards)


def agent_notices() -> None:
    """``agent-notice.json`` holds the words of one notice; the gateway wakes the main agent with it, once."""
    from gateway import session_agent_message
    start = session_agent_message.start

    async def watch(authority):
        while True:
            await asyncio.sleep(0.2)
            if (text := control("agent-notice.json", None)) and await session_agent_message._wake_main(
                    authority, text, "held:synthetic"):
                return

    def started(authority):
        start(authority)
        authority._synthetic_notices = asyncio.create_task(watch(authority), name="synthetic-notices")

    session_agent_message.start = started


def home_notes() -> None:
    """``home-notes.json`` holds the main chat's task and project lines, as the gateway's own senders admit them, once."""
    from gateway import session_agent_message, session_home
    start = session_agent_message.start

    async def watch(authority):
        while not (notes := control("home-notes.json", None)):
            await asyncio.sleep(0.2)
        for index, note in enumerate(notes):
            if "kind" in note:
                await session_home.admit_project_note(authority, f"synthetic-note-{index}", note)
            else:
                await session_home.admit_attention(authority, {"execution_id": f"synthetic-task-{index}"},
                                                   f"{note['title']} — {note['recap']}", task=note)

    def started(authority):
        start(authority)
        authority._synthetic_home_notes = asyncio.create_task(watch(authority), name="synthetic-home-notes")

    session_agent_message.start = started


def install_fleet() -> None:
    import real_pair_fleet
    real_pair_fleet.install(control)


def write_home(port: int) -> None:
    import yaml
    from hermes_cli import fork_subscriptions as subscriptions
    seats = {}
    for key in subscriptions.CLAUDE_SEATS:
        directory = control_dir() / "seats" / key
        directory.mkdir(parents=True, exist_ok=True)
        seats[key] = {"directory": str(directory), "identity_sha256": subscriptions.identity_hash(key + "@example.invalid")}
    seats[subscriptions.CODEX] = {"identity_sha256": subscriptions.identity_hash("openai@example.invalid")}
    config_path = hermes_home() / "config.yaml"
    if not config_path.exists():
        hermes_home().mkdir(parents=True, exist_ok=True)
        config_path.write_text(yaml.safe_dump({
            "model": {"default": "claude-opus-5-5", "provider": "claude-max"},
            "fork_subscriptions": {"enabled": True, "accounts": seats},
            "memory": {"memory_enabled": False, "user_profile_enabled": False},
            # REAL_PAIR_WS_WIRE_COMPRESSION=0: the gateway refuses the client's deflate-stream request.
            "dashboard": {"ws_wire_compression": os.environ.get("REAL_PAIR_WS_WIRE_COMPRESSION") != "0"},
        }), encoding="utf-8")
    # One user skill for the composer's `/` list; its body proves the expansion reached the model.
    skill = hermes_home() / "skills" / "real-pair-demo" / "SKILL.md"
    skill.parent.mkdir(parents=True, exist_ok=True)
    skill.write_text("---\nname: real-pair-demo\ndescription: Real-pair fixture skill.\n---\n\n"
                     "REAL_PAIR_SKILL_BODY: answer in one line.\n", encoding="utf-8")
    # The project evidence a new project needs: a repo in the dev folders.
    for repo in ("Gimme", "hermes-agent"):
        (Path(os.environ["HOME"]) / "GitHub" / repo / ".git").mkdir(parents=True, exist_ok=True)


def main() -> int:
    control = control_dir()
    if not (hermes_home().is_relative_to(control) and Path(os.environ["HOME"]).resolve().is_relative_to(control)):
        raise SystemExit("the real-pair backend only runs in a home under its control directory")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    port = server.server_address[1]
    from agent.memory_provider import spawn_context_thread
    spawn_context_thread(server.serve_forever, name="real-pair-model").start()
    write_home(port)
    install_fakes(port)
    hold_turn_store()
    stall_boards()
    agent_notices()
    home_notes()
    install_fleet()
    (control / "model-port").write_text(str(port))
    from gateway.run import start_gateway
    ok = asyncio.run(start_gateway(replace=False, verbosity=1, sessions_only=True))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
