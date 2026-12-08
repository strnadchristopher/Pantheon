"""An authenticated activity read follows the session's owning profile."""

import asyncio
import json
from pathlib import Path

from websockets.asyncio.client import connect

from agent.activity_ledger import ActivityEvent, ActivityKind, ActivityLedger
from tests.gateway.test_multiplex_cold_profile_sidebar_mutation import (
    create_via_ws, desktop_ensure, multiplex_daemon,
)


async def _read_activity(endpoint, session_id):
    from hermes_cli.gateway_client import _session_ticket
    from types import SimpleNamespace

    ticket = _session_ticket(Path(endpoint["profile_id"]), SimpleNamespace(**endpoint), purpose="interactive")
    async with connect(endpoint["api_origin"].replace("http:", "ws:") + "/api/ws",
                       subprotocols=["hermes-gateway-v1", "hermes-gateway-ticket." + ticket]) as ws:
        await ws.send(json.dumps({"id": 1, "method": "session.activity", "params": {"session_id": session_id}}))
        async with asyncio.timeout(10):
            while True:
                response = json.loads(await ws.recv())
                if response.get("id") == 1:
                    return response


def test_activity_read_stays_in_the_authorized_profile(tmp_path):
    repo = Path(__file__).resolve().parents[2]
    with multiplex_daemon(tmp_path) as (home, _, env):
        warm = desktop_ensure(env, repo, "warm")
        cold = desktop_ensure(env, repo, "cold")
        sid = asyncio.run(create_via_ws(cold, "liveness-session"))
        # Two stores hold a ledger with the same id. Only the ticket owning the session
        # may look at activity, and the active launch scope must not override its home.
        ActivityLedger(sid, home / "profiles" / "warm").append(
            ActivityEvent(ActivityKind.MODEL_STARTED, "wrong-profile-model", 1, "warm"))
        ActivityLedger(sid, home / "profiles" / "cold").append(
            ActivityEvent(ActivityKind.FALSE_CONTINUATION, "Unbacked continuation", 2, "cold"))
        response = asyncio.run(_read_activity(cold, sid))
        assert response["result"]["state"] == "stalled", response
        assert [event["ref"] for event in response["result"]["events"]] == ["cold"]
        refused = asyncio.run(_read_activity(warm, sid))
        assert refused["error"]["data"]["reason"] in {"not_found", "permission_denied", "profile_mismatch"}
