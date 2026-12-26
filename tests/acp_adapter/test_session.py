"""Tests for acp_adapter.session: editor cwd translation and comparison."""

import pytest

from acp_adapter import session as acp_session
from acp_adapter.gateway_server import GatewayACPAgent


def test_translate_acp_cwd_converts_windows_drive_path_when_wsl(monkeypatch):
    monkeypatch.setattr("hermes_platform.host.runtime._wsl_detected", True)

    assert acp_session._translate_acp_cwd(r"E:\Projects\AI\paperclip") == "/mnt/e/Projects/AI/paperclip"


@pytest.mark.asyncio
async def test_a_workspace_move_sends_the_gateway_the_translated_cwd_on_wsl(monkeypatch):
    monkeypatch.setattr("hermes_platform.host.runtime._wsl_detected", True)
    agent = GatewayACPAgent()
    sent = []

    class Mutations:
        async def apply(self, client, session_id, kind, payload):
            sent.append(payload)
            return {}

        def acknowledge(self, *args):
            pass

    class Client:
        async def rpc(self, method, **params):
            return {"cwd": "/mnt/c/Users/foo/project"}

    agent._mutations = Mutations()
    assert agent._moved({"cwd": "/tmp/old"}, r"C:\Users\foo\project")
    assert not agent._moved({"cwd": "/mnt/c/Users/foo/project"}, r"C:\Users\foo\project")
    await agent._move_workspace(Client(), "s", r"C:\Users\foo\project")
    assert sent == [{"cwd": "/mnt/c/Users/foo/project"}]


class TestSymlinkAliasNormalization:
    """Ported from PrimeIntellect-ai/prime-agent#628 — symlink aliases of the
    same directory (macOS ``/var`` vs ``/private/var``, ``/tmp`` vs
    ``/private/tmp``) must compare equal, or ACP history filters silently drop
    a workspace's own sessions."""

    @pytest.mark.require_symlinks
    def test_symlink_alias_compares_equal(self, tmp_path):
        real = tmp_path / "real"
        real.mkdir()
        alias = tmp_path / "alias"
        alias.symlink_to(real)
        assert acp_session._normalize_cwd_for_compare(
            str(alias)
        ) == acp_session._normalize_cwd_for_compare(str(real))

    def test_distinct_dirs_still_compare_different(self, tmp_path):
        a = tmp_path / "a"
        b = tmp_path / "b"
        a.mkdir()
        b.mkdir()
        assert acp_session._normalize_cwd_for_compare(
            str(a)
        ) != acp_session._normalize_cwd_for_compare(str(b))

    def test_missing_path_keeps_lexical_normalization(self):
        # realpath(strict=False) is lexical for nonexistent paths, so cwds
        # that don't exist on this host (e.g. WSL-translated drives) behave
        # exactly as the old normpath comparison did.
        assert acp_session._normalize_cwd_for_compare(
            "/nonexistent-hermes-test/x/../y"
        ) == acp_session._normalize_cwd_for_compare("/nonexistent-hermes-test/y")
