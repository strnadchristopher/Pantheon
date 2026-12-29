"""An agent's ``pantheon gateway restart``: what is accepted, who may ask, and the loop guard."""
import json
import os

import pytest

from gateway import agent_restart
from tools.terminal_tool_guards import gateway_lifecycle_block


@pytest.fixture
def chat(tmp_path, monkeypatch):
    """A chat turn whose gateway accepts the restart and cuts the turn at once."""
    monkeypatch.setattr(agent_restart, '_path', lambda: tmp_path / 'agent-restarts.json')
    monkeypatch.setattr(agent_restart, '_ask_gateway', lambda: True)
    monkeypatch.setattr('tools.context.is_interrupted', lambda: True)
    session = {'id': 'chat-1'}
    monkeypatch.setattr('gateway.session_context.bound_session_env', lambda name: session['id'])
    return session


@pytest.mark.parametrize('command', ['pantheon gateway restart', 'hermes gateway restart --force',
                                     '  pantheon gateway restart 2>&1 '])
def test_the_restart_command_alone_is_routed(command, monkeypatch, tmp_path):
    monkeypatch.setattr('gateway.systemd_scope._is_supervised_gateway_process', lambda: True)
    assert agent_restart.is_restart_request(command)
    assert gateway_lifecycle_block(command=command, env=None, env_type='local', cwd=str(tmp_path),
                                   workdir=None, session_key='s') is None


@pytest.mark.parametrize('command', [
    'pantheon gateway stop', 'hermes gateway restart && echo done', 'hermes gateway restart; true',
    'hermes gateway restart --all', 'hermes gateway restart\necho done', 'systemctl --user restart hermes-gateway',
    f'kill -9 {os.getpid()}', 'hermes gateway restart --latest',
    'curl -X POST http://127.0.0.1:9120/api/hermes/fork-runtime/restart',
])
def test_everything_else_stays_blocked_and_names_the_supported_command(command, monkeypatch, tmp_path):
    monkeypatch.setattr('gateway.systemd_scope._is_supervised_gateway_process', lambda: True)
    assert not agent_restart.is_restart_request(command)
    blocked = gateway_lifecycle_block(command=command, env=None, env_type='local', cwd=str(tmp_path),
                                      workdir=None, session_key='s')
    assert blocked and 'pantheon gateway restart' in json.loads(blocked)['error']


def test_one_restart_per_chat_then_a_limit_across_chats(chat):
    assert agent_restart.restart_from_agent()['exit_code'] == 0
    again = agent_restart.restart_from_agent()
    assert again['status'] == 'blocked' and 'loop' in again['error']
    for number in range(2, agent_restart.MAX_RESTARTS + 1):
        chat['id'] = f'chat-{number}'
        assert agent_restart.restart_from_agent()['exit_code'] == 0
    chat['id'] = 'one-too-many'
    assert agent_restart.restart_from_agent()['status'] == 'blocked'


def test_a_restart_the_gateway_refused_does_not_count(chat, monkeypatch):
    monkeypatch.setattr(agent_restart, '_ask_gateway', lambda: False)
    assert agent_restart.restart_from_agent()['status'] == 'error'
    monkeypatch.setattr(agent_restart, '_ask_gateway', lambda: True)
    assert agent_restart.restart_from_agent()['exit_code'] == 0


def test_runs_nothing_would_continue_cannot_ask(chat, monkeypatch):
    from agent.delegation_context import delegated_child_context
    with delegated_child_context():
        assert agent_restart.restart_from_agent()['status'] == 'blocked'
    monkeypatch.setattr('approval.context._is_cron_approval_context', lambda: True)
    assert agent_restart.restart_from_agent()['status'] == 'blocked'


def test_only_the_asking_chat_is_told_and_only_by_the_next_process(chat, monkeypatch):
    monkeypatch.setattr(agent_restart, '_build', lambda: 'aaaa1111')
    agent_restart.restart_from_agent()
    assert agent_restart.report_for({'chat-1'}) == ''  # still the process being replaced
    monkeypatch.setattr(agent_restart.os, 'getpid', lambda: -1)
    monkeypatch.setattr(agent_restart, '_build', lambda: 'bbbb2222')
    assert 'Build before: aaaa1111. Build now: bbbb2222.' in agent_restart.report_for({'chat-1', 'x'})
    assert agent_restart.report_for({'chat-2'}) == ''
