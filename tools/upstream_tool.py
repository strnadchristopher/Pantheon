"""The Updates chat's constrained interface to the intake ledger."""

import json
import re
import subprocess

from gateway.session_policy import active_policy
from hermes_cli.upstream.intake import Intake
from hermes_cli.upstream.ledger import PENDING, GroupView, State
from tools.registry import registry


def _in_updates() -> bool:
    policy = active_policy()
    return policy is not None and policy.source == "updates"


def _view(group: GroupView) -> dict:
    """A group as the model reads it: recorded facts only. The scan's base commit and unrecorded
    (null) fields are for the Updates card; they would only add tokens here."""
    return {key: value for key, value in group.items() if key != "base" and value is not None}


def _read_briefing(intake: Intake, args: dict) -> dict:
    snapshot = intake.status()
    group_id = args.get("group")
    if isinstance(group_id, str) and group_id:
        group = next((group for group in snapshot["groups"] if group["id"] == group_id), None)
        if group is None:
            raise ValueError(f"Unknown upstream group {group_id!r}")
        return {"group": _view(group)}
    query = args.get("query") or ""
    offset = args.get("offset", 0)
    if not isinstance(query, str) or type(offset) is not int or offset < 0:
        raise ValueError("Provide a text query and a nonnegative offset")
    query = query.casefold().strip()
    groups = [group for group in snapshot["groups"] if group["state"] in PENDING and (
        not query or query in group["title"].casefold()
        or query == "security" and re.search(r"\bcve-\d+\b", group["title"], re.IGNORECASE)
    )]
    limit = 20
    return {
        "undecided": snapshot["count"], "matches": len(groups),
        "groups": [_view(group) for group in groups[offset:offset + limit]],
        "next_offset": offset + limit if offset + limit < len(groups) else None,
    }


def _review(args: dict, **_kwargs) -> str:
    if not _in_updates():
        return json.dumps({"error": "Open the dedicated Updates chat to review upstream changes"})
    intake = Intake()
    action = args.get("action")
    try:
        if action == "status":
            return json.dumps(_read_briefing(intake, args))
        if action not in ("take", "skip") or not isinstance(args.get("group"), str):
            raise ValueError("Choose take or skip and provide a group ID")
        reason = args.get("reason", "")
        if not isinstance(reason, str):
            raise ValueError("The reason must be text")
        state = State.TAKEN if action == "take" else State.SKIPPED
        snapshot = intake.decide(args["group"], state, reason)
        return json.dumps(_view(next(group for group in snapshot["groups"] if group["id"] == args["group"])))
    except (ValueError, OSError, TimeoutError, subprocess.TimeoutExpired) as exc:
        return json.dumps({"error": str(exc)})


registry.register(
    name="pantheon_upstream", toolset="upstream", handler=_review,
    schema={
        "name": "pantheon_upstream",
        "description": "Review the upstream briefing and its group IDs. On explicit user request, "
                       "take a group on a local review branch or skip it with a reason.",
        "parameters": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["status", "take", "skip"]},
                "group": {"type": "string", "description": "Group ID to inspect or act on."},
                "query": {"type": "string", "description": "Filter status by title. Security also matches CVE titles."},
                "offset": {"type": "integer", "description": "Status page offset returned as next_offset."},
                "reason": {"type": "string", "description": "Required for skip."},
            },
            "required": ["action"],
            "additionalProperties": False,
        },
    },
)