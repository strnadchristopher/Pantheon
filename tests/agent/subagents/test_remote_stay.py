"""A subagent's stay on another machine, from its place in line to its branch coming home. The scheduler and helper are
stand-ins; git, the files and every command are real."""
from collections import namedtuple
import json
import sys
import threading
from unittest.mock import patch

import pytest

from agent.subagents import remote, remote_worktree
from terminal_backends import fleet
from tests.agent.test_subagent_remote_worktree import Tree, git, make_repo
from tests.terminal_backends.test_fleet_environment import Machine
from tests.waiting import wait_until

pytestmark = pytest.mark.skipif(sys.platform == 'win32', reason='helpers run on Linux and macOS')
Place = namedtuple('Place', 'id state host ssh run why leave', defaults=(False,))


class Hosts(Machine):
    """Each host is a home directory of this one."""

    def __init__(self, root):
        super().__init__()
        self.root = root

    def start(self, host, argv, *, job, env=None, **given):
        super().start(host, argv, job=job, env={**(env or {}), 'HOME': str(self.root / host)}, **given)


class Scheduler:
    def __init__(self, root, *hosts):
        self.root, self.hosts, self.runs, self.log = root, list(hosts), 0, []
        self.now = None
        for host in hosts:
            (root / host).mkdir()

    def _give(self, sid):
        host = self.hosts.pop(0) if self.hosts else None
        self.runs += bool(host)
        self.now = Place(sid, 'reserved' if host else 'waiting', host, str(self.root / host) if host else None,
                         f'{sid}/{self.runs}', 'every computer is taken')
        return self.now

    def request(self, ask):
        self.log.append('request')
        return self.now if self.now and self.now.state != 'waiting' else self._give(ask['id'])

    def status(self, sid):
        self.asked = getattr(self, 'asked', 0) + 1
        return self.now if self.now.state != 'waiting' else self._give(sid)

    def started(self, sid):
        return True

    def release(self, sid, outcome='finished'):
        self.log.append(outcome)


@pytest.fixture(autouse=True)
def local_git(monkeypatch):
    planned = remote_worktree.plan

    def plan(*args):
        made = planned(*args)
        return made and Tree(made.repo_root, made.ssh, made.name, made.base)
    monkeypatch.setattr(remote_worktree, 'plan', plan)
    monkeypatch.setattr(remote, '_POLL_S', 0.01)


@pytest.fixture
def repo(tmp_path):
    return make_repo(tmp_path)


def stay(repo, scheduler, client, **given):
    return remote.RemoteStay('sa-9', 'sa-9', 'a task', str(repo), placement=scheduler, client=client, **given)


def shell(command):
    from tools.terminal_tool import terminal_tool
    return terminal_tool(command=command, task_id='sa-9')


def test_the_childs_own_tools_run_there_and_its_branch_comes_home(repo, tmp_path):
    from tools.code_execution_tool import _get_or_create_env
    from tools.terminal_tool import register_container_alias
    register_container_alias('sa-9', 'parent')
    scheduler, client = Scheduler(tmp_path, 'sonnet'), Hosts(tmp_path)
    run = stay(repo, scheduler, client)
    route = run.begin()
    shell('echo more >> a.txt && git -c user.name=t -c user.email=t@t commit -qam work')
    assert _get_or_create_env('sa-9')[1] == 'fleet'  # execute_code follows its subagent too
    home = run.end()
    assert route.cwd.startswith(str(tmp_path / 'sonnet'))
    assert git(repo, 'show', f"{home['branch']}:a.txt") == 'base\nmore'
    assert scheduler.log == ['request', 'finished']
    assert (repo / 'a.txt').read_text() == 'base\n'


def test_a_dead_machine_moves_the_subagent_with_its_last_snapshot(repo, tmp_path):
    scheduler, client = Scheduler(tmp_path, 'sonnet', 'haiku'), Hosts(tmp_path)
    run = stay(repo, scheduler, client)
    run.begin()
    shell('echo kept > new.txt')
    run._kept, run._kept_at = remote_worktree.snapshot(run.tree, run._run), 0.0
    scheduler._give('sa-9')
    said = shell('echo never > never.txt')
    assert 'was not run' in said and 'another machine' in said
    said = shell('cat new.txt; pwd -P')
    assert 'kept' in said and str(tmp_path / 'haiku') in said
    assert not list(tmp_path.glob('*/.pantheon-fleet/work/*/never.txt'))
    run.end()


def test_stopping_a_waiting_subagent_gives_its_place_up(repo, tmp_path):
    scheduler = Scheduler(tmp_path)
    with pytest.raises(remote.PlacementCancelled):
        stay(repo, scheduler, Hosts(tmp_path), cancelled=lambda: True).begin()
    assert scheduler.log == ['request', 'stopped']


def test_a_subagent_that_runs_nothing_still_checks_in_until_its_end(repo, tmp_path, monkeypatch):
    monkeypatch.setattr(remote, '_CHECK_IN_EVERY_S', 0.01)
    scheduler = Scheduler(tmp_path, 'sonnet')
    run = stay(repo, scheduler, Hosts(tmp_path))
    run.begin()
    before = scheduler.asked if hasattr(scheduler, 'asked') else 0
    wait_until(lambda: getattr(scheduler, 'asked', 0) > before + 2)
    run.end()
    wait_until(lambda: not [t for t in threading.enumerate() if t.name == 'fleet-place-sa-9'])


def test_after_its_end_a_late_command_never_runs_on_this_host(repo, tmp_path):
    run = stay(repo, Scheduler(tmp_path, 'sonnet'), Hosts(tmp_path))
    run.begin()
    run.end()
    marker = tmp_path / 'ran-here'
    shell(f'touch {marker}')
    assert not marker.exists()


def test_a_continued_subagent_goes_on_from_what_came_home(repo, tmp_path):
    client = Hosts(tmp_path)
    first = stay(repo, Scheduler(tmp_path, 'sonnet'), client)
    first.begin()
    shell('echo unfinished > new.txt')
    first.end()
    again = stay(repo, Scheduler(tmp_path, 'haiku'), client, resumed=True)
    again.begin()
    said = shell('cat new.txt; pwd -P')
    assert 'unfinished' in said and str(tmp_path / 'haiku') in said
    again.end()


@pytest.mark.parametrize('still_on', [True, False])
def test_continuing_asks_for_a_machine_again_even_if_its_last_directory_exists_here(repo, tmp_path, monkeypatch, still_on):
    from hermes_constants import get_hermes_home
    from agent.subagents.spawn import delegate_task
    from tests.tools.test_delegate_continue import _parent, _ScriptedModel
    from tools.terminal_tool import record_session_cwd, terminal_tool

    def remote_tools(on):
        (get_hermes_home() / 'config.yaml').write_text(json.dumps({'delegation': {'remote_tools': on}}))
    client, given, ran = Hosts(tmp_path), [], []
    real = remote.RemoteStay

    def on_next_host(*args, **kwargs):
        given.append(Scheduler(tmp_path, f'host{len(given)}'))
        return real(*args, **{**kwargs, 'placement': given[-1], 'client': client})
    monkeypatch.setattr(remote, 'RemoteStay', on_next_host)

    class Works(_ScriptedModel):
        def __call__(self, **kw):
            child = super().__call__(**kw)
            answer = child.run_conversation.side_effect

            def run_conversation(user_message, conversation_history=None, **rest):
                task = rest.get('task_id') or child._subagent_id
                ran.append(json.loads(terminal_tool(command=f'echo "$HOME"; cd {tmp_path}', task_id=task)))
                return answer(user_message, conversation_history=conversation_history, **rest)
            child.run_conversation.side_effect = run_conversation
            return child
    parent = _parent()
    parent._current_task_id = 'parent-task'
    record_session_cwd('parent-task', str(repo))
    with patch('run_agent.AIAgent', side_effect=Works()):
        remote_tools(True)
        out = json.loads(delegate_task(tasks=[{'goal': 'write it'}], background=False, parent_agent=parent))
        sid = out['results'][0]['subagent_id']
        remote_tools(still_on)
        json.loads(delegate_task(action='continue', subagent_id=sid, message='go on', background=False,
                                 parent_agent=parent))
    assert str(tmp_path / 'host0') in ran[0]['output'], ran
    assert len(given) == (2 if still_on else 1)
    assert ran[1]['exit_code'] == 0 and (str(tmp_path / 'host1') in ran[1]['output']) is still_on, ran
