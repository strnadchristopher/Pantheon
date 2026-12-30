"""Settings → Approvals: reads what the gate reads, and its edits change what the gate does next."""
import asyncio

import hermes_yaml as yaml
import pytest

from tests.gateway.fixtures.local_recovery_probe import rpc, websocket
from tests.gateway.test_session_busy_controls import owner


@pytest.mark.platforms("linux")
def test_the_page_reads_and_edits_only_what_it_shows(tmp_path):
    config = {'approvals': {'mode': 'off', 'timeout': 60, 'deny': ['rm -rf /srv/*']},
              'command_allowlist': ['recursive delete', 'git push --force']}
    with owner(tmp_path, config=config) as (home, _peer, desc):
        async def probe():
            async with websocket(home, desc) as ws:
                first = (await rpc(ws, 'approvals.settings'))['result']
                assert first == {'mode': 'off', 'timeout_s': 60, 'protected_files': True, 'protected_extra': [],
                                 'always_allowed': ['git push --force', 'recursive delete'],
                                 'started_with_yolo': False, 'managed': []}
                changed = (await rpc(ws, 'approvals.settings.update', timeout_s=900))['result']
                assert changed == {**first, 'timeout_s': 900}
                changed = (await rpc(ws, 'approvals.settings.update', revoke='recursive delete'))['result']
                assert changed == {**first, 'timeout_s': 900, 'always_allowed': ['git push --force']}
                again = await rpc(ws, 'approvals.settings.update', revoke='recursive delete')
                assert again['result'] == changed
                for params in ({}, {'timeout_s': 5}, {'timeout_s': True}, {'revoke': ''},
                               {'protected_files': False}, {'mode': 'off'}):
                    refused = await rpc(ws, 'approvals.settings.update', **params)
                    assert refused.get('error', {}).get('message') == 'invalid_params', params
        asyncio.run(probe())
        saved = yaml.safe_load((home / 'config.yaml').read_text())
        assert saved['approvals'] == {'mode': 'off', 'timeout': 900, 'deny': ['rm -rf /srv/*']}
        assert saved['command_allowlist'] == ['git push --force'] and 'security' not in saved


def test_a_removed_entry_stops_covering_the_chat_that_granted_it():
    from approval import gate
    gate.approve_session('chat-a', 'recursive delete')
    gate.approve_session('chat-a', 'git push --force')
    try:
        gate.forget_session_grants('recursive delete')
        assert not gate.is_approved('chat-a', 'recursive delete')
        assert gate.is_approved('chat-a', 'git push --force')
    finally:
        gate.clear_session('chat-a')
