"""The owner and the standalone desktop transport share the cleanup settings."""

import os
import time
from types import SimpleNamespace

import pytest

from agent.janitor import service
from agent.janitor.ledger import Ledger
from agent.janitor.policy import DAY, Kind
from gateway.session_authority import SessionAuthority
from gateway.session_controls import AuthorityConnection
from hermes_constants import get_hermes_home
from tests.gateway.fixtures.storage_handles import close_storage_handles, storage_handle


@pytest.mark.asyncio
async def test_cleanup_settings_and_run_follow_the_selected_owner(tmp_path, monkeypatch):
    primary = get_hermes_home()
    secondary = tmp_path / "synthetic-secondary"
    secondary.mkdir()
    db = storage_handle(secondary)
    epoch = db.runtime.begin_epoch(instance_id="cleanup")
    runner = SimpleNamespace(config=SimpleNamespace(multiplex_profiles=True))
    owner = SessionAuthority(runner, profile_id=str(secondary), instance_id="cleanup",
                             epoch=epoch, persistence=db)
    config = secondary / "config.yaml"
    config.write_text("cleanup:\n  enabled: true\n", encoding="utf-8")
    reader = AuthorityConnection(owner, object(), {"user_id": "read", "capabilities": ["session:read"]})
    control = AuthorityConnection(owner, object(), {
        "user_id": "write", "capabilities": ["session:read", "session:control"],
    })
    before_env = os.environ.get("HERMES_HOME")

    async def dispatch(client, method, **params):
        return await client.dispatch({"id": 1, "method": method, "params": params})

    try:
        first = await dispatch(reader, "cleanup.status")
        assert first["result"]["settings"]["enabled"], first
        assert (await dispatch(reader, "cleanup.run"))["error"]["message"] == "permission_denied"
        invalid = await dispatch(control, "cleanup.configure", warn_mib=30, act_mib=50, critical_mib=20)
        assert invalid["error"]["message"] == "invalid_params"
        updated = await dispatch(control, "cleanup.configure", enabled=False, warn_mib=100, act_mib=50, critical_mib=20)
        assert updated["result"]["settings"]["enabled"] is False, updated
        assert updated["result"]["settings"]["warn_mib"] == 100
        for home in (primary, secondary):
            resource = home / "fixture-scratch"
            resource.mkdir()
            Ledger(home).record(resource, Kind.SCRATCH, "fixture-session", "test scratch")
        later = time.time() + 30 * DAY
        monkeypatch.setattr(service, "time", SimpleNamespace(time=lambda: later))
        result = await dispatch(control, "cleanup.run")
        assert result["result"]["last_run"]["source"] == "desktop", result
        assert result["result"]["last_run"]["removed"] == 1
        assert not (secondary / "fixture-scratch").exists()
        assert (primary / "fixture-scratch").exists()
        with Ledger(primary).connect() as connection:
            assert Ledger.state(connection, "last_run") is None
        assert os.environ.get("HERMES_HOME") == before_env
    finally:
        await control.close()
        await reader.close()


def test_legacy_desktop_transport_reads_and_configures_cleanup():
    from tui_gateway.server import dispatch

    def call(method, **params):
        return dispatch({"id": 1, "method": method, "params": params})

    status = call("cleanup.status")
    assert status["result"]["settings"]["enabled"], status
    defaults = status["result"]["settings"]
    assert defaults["act_mib"] == 3072 and defaults["worktree_roots"] == []
    assert defaults["merged_grace_hours"] == 24 and defaults["worktree_days"] == 14
    refused = call("cleanup.configure", critical_mib=defaults["act_mib"])
    assert refused.get("error"), refused
    changed = call("cleanup.configure", enabled=False)
    assert changed["result"]["settings"]["enabled"] is False, changed
    assert call("cleanup.run")["result"]["last_run"]["source"] == "desktop"
