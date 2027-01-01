#!/usr/bin/env python3
"""``agent_message``: a delegate_task child's own line to the other agents.

Children never get ``desktop_project`` (it moves the chat's workspace and settles its card), so this carries only
its messaging. The gateway signs each message from the child's registry record, never from the arguments."""

import json

from agent.delegation_context import is_delegated_child_context
from gateway.session_agent_message import child_find, child_read, child_send
from tools.registry import no_cache_check_fn, registry

_ACTIONS = {
    "agents": lambda args, tid: child_find(tid, args.get("name")),
    "message": lambda args, tid: child_send(tid, args.get("name"), args.get("text"), args.get("kind")),
    "read": lambda args, tid: child_read(tid, args.get("wait")),
}


def _handle(args, **kw):
    action = _ACTIONS.get((args.get("action") or "").strip())
    if action is None:
        return json.dumps({"success": False, "error": "action is agents, message or read"})
    if not is_delegated_child_context():
        return json.dumps({"success": False, "error": "This is a subagent's tool; use desktop_project message"})
    try:
        return json.dumps(action(args, str(kw.get("task_id") or "")))
    except (OSError, ValueError) as exc:
        return json.dumps({"success": False, "error": str(exc)})


registry.register(
    name="agent_message",
    toolset="agent_messages",
    schema={
        "name": "agent_message",
        "description": (
            "Talk to the user's other agents. They are project threads, Project Managers, the main agent and other "
            "subagents; you are signed as a subagent of your parent's chat. agents: who is working, on what (name: one project). message: send "
            "text to one, only to ask about their work, flag a conflict or hand over a finding. read: messages sent "
            "to you, waiting up to `wait` seconds for one. A reply you have not read when you finish goes to your parent."
        ),
        "parameters": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["agents", "message", "read"]},
                "name": {"type": "string", "description": "message: agent name, session id, or a subagent's address."},
                "text": {"type": "string"},
                "kind": {"type": "string", "enum": ["question", "blocker", "result", "correction", "handoff", "fyi"],
                         "description": "message: fyi waits for their next turn; the others start one. handoff is new work."},
                "wait": {"type": "integer", "description": "read: 0-120."},
            },
            "required": ["action"],
        },
    },
    handler=_handle,
    check_fn=no_cache_check_fn(is_delegated_child_context),
)
