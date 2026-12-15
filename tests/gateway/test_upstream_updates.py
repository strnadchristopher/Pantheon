import json

import pytest

from gateway.session_contract import SessionRef
from gateway.session_controls import AuthorityConnection
from hermes_cli.upstream.ledger import Group, Ledger, Patch, State
from tui_gateway.contracts.registry import CANONICAL_METHODS, EVENTS
from tui_gateway.contracts.upstream import UpstreamStatus

from tests.gateway.test_local_authority_transitions import local_session
from persistence_assembly import close_stores_under


@pytest.mark.asyncio
async def test_updates_rpc_uses_owner_ledger_and_converges_on_a_scoped_session(tmp_path, monkeypatch):
    authority, connection, _ = await local_session(tmp_path, monkeypatch)
    monkeypatch.setattr("gateway.run._load_gateway_config", lambda *_: {"platform_toolsets": {"cli": ["terminal"]}})
    authority.runner._adapter_for_source = lambda source: authority.runner.adapters.get(source.platform)
    operator = AuthorityConnection(authority, object(), {"user_id": "owner"}, operator=True)
    path = tmp_path / "upstream" / "ledger.json"
    path.parent.mkdir()
    ledger = Ledger(path)
    ledger.add(Group("fixture", "fix: restore provider", State.RECOMMENDED, "Fixes a crash.",
                     ["providers.py"], False, [Patch("fixture-sha", False)], "base"))
    ledger.save()

    async def request(method, params=None, peer=operator):
        return await peer.dispatch({"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}})

    try:
        denied = await request("upstream.status", peer=connection)
        assert denied["error"]["message"] == "permission_denied"
        assert (await request("session.create", {"source": "updates"}, peer=connection))["error"]
        initial = UpstreamStatus.model_validate((await request("upstream.status"))["result"])
        assert initial.count == 1
        assert (await request("upstream.decide", {"group": "fixture", "action": "skip"}))["error"]
        assert (await request("upstream.decide", {"group": "fixture", "action": "push"}))["error"]
        opened = (await request("upstream.open"))["result"]
        assert (await request("upstream.open"))["result"] == opened
        assert initial.session_id == opened["session_id"]
        ref = SessionRef(authority.profile_id, opened["session_id"])
        info = (await request("session.info", {"session_id": ref.session_id}))["result"]
        assert info["source"] == "updates"
        from gateway.session_policy import policy_for_source, policy_scope
        from agent.runtime_scope import bind_profile_scope
        from tools.upstream_tool import _review
        policy = policy_for_source(authority.runner, authority.sessions[ref.session_id].source)
        assert policy.toolsets == ("upstream",)
        assert policy.current_toolsets({"platform_toolsets": {"cli": ["terminal"]}}) == ("upstream",)
        assert policy.config()["mcp_servers"] == {}
        assert "error" in json.loads(_review({"action": "status"}))
        with bind_profile_scope(tmp_path, hydrate_secrets=False), policy_scope(policy, authority=authority):
            result = json.loads(_review({"action": "status", "query": "provider"}))
        assert result["matches"] == 1 and result["groups"][0]["id"] == "fixture"
        # The model reads recorded facts only: no scan base, no unrecorded (null) fields.
        assert not {"base", "pantheon_commit", "conflict_files", "checks"} & set(result["groups"][0])
        decided = await request("upstream.decide", {"group": "fixture", "action": "skip", "reason": "Deferred"})
        snapshot = UpstreamStatus.model_validate(decided["result"])
        assert snapshot.count == 0
        assert snapshot.groups[0].state == State.SKIPPED
        assert CANONICAL_METHODS["upstream.status"].result is UpstreamStatus
        assert "upstream.changed" in EVENTS
    finally:
        await operator.close()
        await connection.close()
        close_stores_under(authority.persistence.scope.profile_dir)
