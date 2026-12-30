"""Synthetic activity shelf and session tracker journeys."""
import json
import time


CHILD_ACTIVITY_METHODS = frozenset(("session.transcript", "subagent.steer"))
ACTIVITY_METHODS = CHILD_ACTIVITY_METHODS | {"subagent.list", "subagent.tail", "subagent.interrupt", "process.list", "process.kill"}


def guard_child_resume(fixture, sid):
    if fixture.activity and any(
        child["child_session_id"] == sid and child["status"] == "running"
        for child in fixture.activity["children"].values()
    ):
        raise ValueError("active_subagent")


def submit_activity(fixture, sid, text):
    if start := _ACTIVITY_PROMPTS.get(text.casefold()):
        start(fixture, sid)
        return True
    return False


def start_activity_worker(fixture, parent, ident, goal, title, row, parent_id=None):
    child_sid = f"activity-{ident}"
    fixture.sessions[child_sid] = {"title": title, "source": "subagent", "parent": parent, "running": False, "seq": 0,
                                "generation": 0, "prompts": [], "messages": [
                                    {"role": "user", "text": goal, "row_id": 930001 + 2 * row},
                                    {"role": "assistant", "text": "Working on it.", "row_id": 930002 + 2 * row}]}
    child = {"subagent_id": ident, "goal": goal, "child_session_id": child_sid, "model": "Mock",
             "status": "running", "accepting_steer": True, "started_at": time.time() - 12}
    if parent_id:
        child["parent_id"] = parent_id
    fixture.activity["children"][ident] = child
    fixture.event(parent, "subagent.start", child)

def start_activity(fixture, sid):
    fixture.activity = {"session": sid, "children": {}, "processes": []}
    fixture.activity_phase = "two"
    # Each worker has its own stored session. The reader's is titled; the
    # tester's is not yet, so its card falls back to a short cut of its
    # (deliberately long) task prompt.
    workers = (("reader", "Review the activity lifecycle", "Lifecycle review"),
               ("tester", "Verify session recovery after reopening the chat and confirm that every worker "
                          "comes back with its own controls.\n\nContext: the activity shelf moved.", ""))
    # The turn thinks first: a live, collapsed thinking row above its tool lines.
    fixture.event(sid, "reasoning.delta", {"text": "Check the activity contracts before touching the shelf.\n\n"
                                                "The cards must say what each worker is doing."})
    # Each child's call carries its phrasable `tool_args`, so its card can name the object.
    calls = {"reader": ("read_file", {"path": "apps/desktop-gpui/src/ui.rs"}),
             "tester": ("terminal", {"command": "ssh archie journalctl -u hermes-gateway -n 50"})}
    for row, (ident, goal, title) in enumerate(workers):
        start_activity_worker(fixture, sid, ident, goal, title, row)
        tool, args = calls[ident]
        fixture.event(sid, "subagent.tool", {"subagent_id": ident, "tool_name": tool, "text": "Checking the session boundary",
                                          "tool_args": args})
        # subagent.list (a reopened tile) recovers the same current call.
        fixture.activity["children"][ident].update(tool_name=tool, tool_args=args)
    todo_state = {"revision": 1, "todos": [
        {"content": "Read the existing activity contracts", "status": "completed"},
        {"content": "Build the compact activity shelf", "status": "completed"},
        {"content": "Check snapshot recovery", "status": "completed"},
        {"content": "Verify the rendered states", "status": "in_progress"},
        {"content": "Review control feedback", "status": "pending"},
        {"content": "Run the final tests", "status": "pending"},
        {"content": "Document the result", "status": "pending"}]}
    fixture.sessions[sid]["todo_state"] = todo_state
    fixture.event(sid, "todo.updated", todo_state)
    fixture.activity["processes"] = [{"session_id": "watch", "command": "cargo watch -x check", "status": "running",
        "uptime_seconds": 18, "output_tail": "Checking hermes-desktop-gpui\nFinished dev profile in 1.8s"}]
    fixture.event(sid, "agent.terminal.output", {"process_id": "watch", "chunk": "Waiting for file changes…\n"})
    fixture.event(sid, "tool.generating", {"name": "terminal"})
    fixture.event(sid, "tool.start", {"tool_id": "check", "name": "terminal", "args": {"command": "cargo check --locked"}})
    fixture.event(sid, "message.delta", {"text": "Reviewing the activity surfaces and session recovery.\n\n```rust\nfn session_ready() -> bool {\n    true\n}\n```", "offset": 0})

def start_session_tracker(fixture, sid):
    fixture.activity = {"session": sid, "children": {}, "processes": [], "tracker": True}
    fixture.activity_phase = "started"
    long_title = ("Compare the session recovery notes with every open chat and the stored transcripts, "
                  "then list each place where the two disagree and what the person would have seen")
    for index in range(1, 19):
        start_activity_worker(fixture, sid, f"worker-{index:02}", f"Inspect sample {index:02}",
                              long_title if index == 2 else f"Worker {index:02}", index)
    start_activity_worker(fixture, sid, "done", "Completed sample", "Completed worker", 19)
    done = fixture.activity["children"]["done"]
    done["status"] = "completed"
    fixture.event(sid, "subagent.complete", done)
    fixture.event(sid, "subagent.spawn_requested", {"subagent_id": "queued", "goal": "Queued sample"})
    fixture.activity["processes"] = [
        {"session_id": "passed", "command": "printf synthetic-success", "status": "exited", "exit_code": 0},
        {"session_id": "failed", "command": "printf synthetic-failure", "status": "exited", "exit_code": 1},
    ]

def child_session_request(fixture, method, p):
    if fixture.quota_log_path:
        with fixture.quota_log_path.with_name("child-routes.jsonl").open("a", encoding="utf-8") as log:
            log.write(json.dumps({"method": method, **p}) + "\n")
    sid, ident = p["session_id"], p["subagent_id"]
    if sid not in fixture.subscriptions:
        raise ValueError("permission_denied")
    child = (fixture.activity["children"].get(ident)
             if fixture.activity and fixture.activity["session"] == sid else None)
    running = child is not None and child["status"] == "running"
    child_sid = child["child_session_id"] if child else None
    if method == "subagent.steer":
        accepting = running and child.get("accepting_steer") is True
        if accepting:
            fixture.append_message(child_sid, "user", p["text"])
            fixture.append_message(child_sid, "assistant", f"{ident} received your message.")
        return {"subagent_id": ident, "status": "queued" if accepting else "rejected", "text": p["text"]}
    cursor = p.get("cursor")
    binding = f"{sid}/{ident}/"
    if cursor is not None and not cursor.startswith(binding):
        raise ValueError("invalid_params")
    start = int(cursor.removeprefix(binding)) if cursor else 0
    rows = fixture.sessions[child_sid]["messages"][start:start + 1] if child else []
    return {"session_id": sid, "subagent_id": ident, "available": child is not None, "running": running,
            "child_session_id": child_sid, "rows": [{"row_kind": "message", **row} for row in rows],
            "next_cursor": f"{binding}{start + len(rows)}" if child else None, "reset": cursor is None}

def finish_target(fixture, sid):
    child = fixture.activity["children"]["worker-18"]
    fixture.append_message(child["child_session_id"], "assistant", "Worker 18 finished the sample.")
    child["status"] = "completed"
    fixture.event(sid, "subagent.complete", child)


def continue_target(fixture, sid):
    child = fixture.activity["children"]["worker-18"]
    child.update(status="running", started_at=time.time())
    fixture.append_message(child["child_session_id"], "user", "Inspect one more sample.")
    # The gateway start event identifies the run. The roster supplies steering authority.
    fixture.event(sid, "subagent.start", {k: v for k, v in child.items()
                                         if k not in ("status", "accepting_steer")})


def make_target_read_only(fixture, sid):
    fixture.activity["children"]["worker-18"]["accepting_steer"] = False
    fixture.event(sid, "subagent.roster", {})


def finish_tracker(fixture, sid):
    for child in fixture.activity["children"].values():
        if child["status"] == "running":
            child["status"] = "completed"
            fixture.event(sid, "subagent.complete", child)
    fixture.activity["tracker"] = False
    fixture.complete(sid, "Synthetic tracker run complete.")


def start_review_worker(fixture, sid):
    # A nested subagent: the reader delegated this review.
    start_activity_worker(fixture, sid, "reviewer", "Inspect the final UI", "UI review", 2, parent_id="reader")


def finish_tools(fixture, sid):
    for ident, name, args in (("check", "terminal", {"command": "cargo check --locked"}),
                              ("source", "read_file", {"path": "src/status_stack_ui.rs"})):
        fixture.event(sid, "tool.complete", {"tool_id": ident, "name": name, "args": args,
                                         "result": {"success": True, "output": "All checks passed"}, "duration_s": 1.8})
        fixture.sessions[sid]["messages"].append({"role": "tool", "name": name, "tool_call_id": ident,
            "args": args, "content": "All checks passed", "duration_s": 1.8})


def finish_activity(fixture, sid):
    for child in fixture.activity["children"].values():
        child["status"] = "completed"
        fixture.event(sid, "subagent.complete", {**child, "summary": "Session recovery verified", "duration_seconds": 42})
    fixture.sessions[sid]["messages"].append({"role": "user", "row_id": 9001,
        "display_kind": "async_delegation_complete", "display_metadata": {"title": "Session recovery", "duration_seconds": 42},
        "content": "## Session recovery verified\n\nThe activity snapshot survives reopening the chat.\n\n- Tool status is preserved.\n- Stop controls remain scoped to the owning session.\n\n```text\nSnapshot: healthy\nReplay: complete\n```"})
    fixture.event(sid, "message.delta", {"text": None})
    fixture.complete(sid, "The activity surfaces are ready for review.")


_ACTIVITY_STAGES = {
    "target-finished": finish_target,
    "target-continued": continue_target,
    "target-read-only": make_target_read_only,
    "all-finished": finish_tracker,
    "three": start_review_worker,
    "tools-done": finish_tools,
    "finished": finish_activity,
}


def activity_tick(fixture):
    if not fixture.activity or not fixture.activity_stage or not fixture.activity_stage.exists():
        return
    phase = fixture.activity_stage.read_text().strip()
    if phase != fixture.activity_phase:
        fixture.activity_phase = phase
        if advance := _ACTIVITY_STAGES.get(phase):
            advance(fixture, fixture.activity["session"])


def activity_request(fixture, method, p):
    if method in CHILD_ACTIVITY_METHODS:
        if not p.get("subagent_id"):
            raise ValueError("unsupported_request")
        return child_session_request(fixture, method, p)
    if not fixture.activity or p.get("session_id") != fixture.activity["session"]:
        return {"subagents": []} if method == "subagent.list" else {"processes": []}
    if method == "subagent.list":
        return {"subagents": [{**child, "title": fixture.sessions[child["child_session_id"]]["title"] or None}
                              for child in fixture.activity["children"].values() if child["status"] == "running"]}
    if method == "subagent.tail":
        return {"available": True, "text": "read_file src/workspace.rs\nChecked event ordering and session ownership.\nSnapshot and live events agree.", "truncated": False}
    if method == "subagent.interrupt":
        child = fixture.activity["children"].get(p["subagent_id"])
        if child:
            child["status"] = "interrupted"
            fixture.event(p["session_id"], "subagent.complete", child)
        return {"found": child is not None}
    if method == "process.list":
        return {"processes": fixture.activity["processes"]}
    if method == "process.kill":
        for process in fixture.activity["processes"]:
            if process["session_id"] == p["process_id"]:
                process["status"] = "exited"
                process["exit_code"] = 0
                return {"status": "killed"}
        return {"status": "not_found"}
    raise ValueError("unsupported_request")
_ACTIVITY_PROMPTS = {"fixture activity": start_activity, "fixture session tracker": start_session_tracker}
