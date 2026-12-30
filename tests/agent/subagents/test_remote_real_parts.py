"""A subagent's stay with nothing of the fleet replaced: the real scheduler, hub and helper processes, one per machine.
Each machine is a home directory of this one, and git reaches it by path instead of SSH."""
import contextlib
from importlib import import_module
import json
import os
from pathlib import Path
import subprocess
import sys
import threading

import psutil
import pytest

from agent.subagents import remote, remote_worktree
from gateway.fleet import hub, install, wire
from gateway.fleet.client import FleetClient, FleetError
from hermes_constants import get_hermes_home
from tests.agent.test_subagent_remote_worktree import Tree, git, make_repo
from tests.gateway.test_fleet import free_port
from tests.waiting import wait_until

pytestmark = pytest.mark.skipif(sys.platform == 'win32', reason='helpers run on Linux and macOS')
REPO = Path(__file__).resolve().parents[3]
machines, placement, store = (import_module(f'plugins.compute-scheduler.{name}') for name in ('machines', 'placement', 'store'))
NAMES = ('sonnet', 'haiku')  # always open


class Machines:
    def __init__(self, root):
        self.root, self.helpers, port = root, {}, free_port()
        self.client = FleetClient(get_hermes_home())
        for name in NAMES:
            (root / name).mkdir()
            config = install.register(get_hermes_home(), name, '127.0.0.1', port)
            config.update(hub=f'ws://127.0.0.1:{port}{wire.PATH}', disk_min=0, max_jobs=8)
            (root / name / 'helper.json').write_text(json.dumps(config), encoding='utf-8')
        with store.opened() as db:
            for name in NAMES:
                db.execute('UPDATE hosts SET ssh=? WHERE name=?', (str(root / name), name))
            db.execute('UPDATE limits SET load_per_core=9999, min_ram_gb=0, min_disk_gb=0')  # they share this machine's load
            db.execute("UPDATE limits SET agents=0 WHERE host='noah'")
        self.hub = hub.start(get_hermes_home())
        for name in NAMES:
            self.helpers[name] = subprocess.Popen(
                [sys.executable, '-m', 'gateway.fleet.helper', str(root / name)], cwd=REPO, stderr=subprocess.DEVNULL,
                env={**os.environ, 'PYTHONPATH': str(REPO), 'HOME': str(root / name)})

    def up(self):
        with contextlib.suppress(FleetError):
            return all(host['connected'] for host in self.client.hosts())
        return False

    def close(self, name):
        with store.opened() as db:
            store.set_override(db, name, 0, available=False, until=None, who='test', words='closed')

    def stop(self):
        with contextlib.suppress(FleetError):
            for job in self.client.jobs(open_only=True):
                self.client.cancel(job['id'])
        for helper in self.helpers.values():
            helper.kill()
            helper.wait()
        self.hub.stop()


@pytest.fixture
def fleet(tmp_path, monkeypatch):
    planned = remote_worktree.plan

    def plan(*args):
        made = planned(*args)
        return made and Tree(made.repo_root, made.ssh, made.name, made.base)
    monkeypatch.setattr(remote_worktree, 'plan', plan)
    monkeypatch.setattr(remote, '_POLL_S', 0.1)
    # Whether someone sits at the computer this test runs on is not the test's business.
    monkeypatch.setattr(machines, 'person_active', lambda said: False)
    found = Machines(tmp_path)
    try:
        wait_until(found.up, timeout=60)
        yield found
    finally:
        found.stop()


@pytest.fixture
def stay(fleet, tmp_path):
    repo = make_repo(tmp_path)
    run = remote.RemoteStay('sa-real', 'sa-real', 'a task', str(repo))
    run.begin()
    run.repo = repo
    yield run
    if not run._over.is_set():
        run.end()


def shell(command):
    from tools.terminal_tool import terminal_tool
    return json.loads(terminal_tool(command=command, task_id='sa-real'))['output']


def test_work_runs_on_a_machine_and_its_branch_comes_home(fleet, stay):
    host = stay._place.host
    assert str(fleet.root / host) in shell('echo more >> a.txt && git -c user.name=t -c user.email=t@t commit -qam work; pwd -P')
    home = stay.end()
    assert git(stay.repo, 'show', f"{home['branch']}:a.txt") == 'base\nmore'
    assert placement.status('sa-real').state == 'ended'
    assert not list((fleet.root / host / '.pantheon-fleet' / 'work').iterdir())


def test_a_machine_that_is_wanted_is_left_with_everything_done_so_far(fleet, stay):
    first = stay._place.host
    second = next(name for name in NAMES if name != first)
    shell('echo kept > new.txt; (sleep 300 >/dev/null 2>&1 &)')
    fleet.close(first)
    said = shell('echo never > never.txt')
    assert 'was not run' in said and str(fleet.root / second) in said
    assert shell('cat new.txt; ls').split() == ['kept', 'a.txt', 'new.txt']
    assert not list((fleet.root / first / '.pantheon-fleet' / 'work').iterdir())


def test_with_nowhere_to_go_a_command_waits_until_the_machine_is_free_again(fleet, stay):
    first = stay._place.host
    for name in NAMES:
        fleet.close(name)
    said = {}
    worker = threading.Thread(target=lambda: said.update(out=shell('echo ran; pwd -P')))
    worker.start()
    worker.join(3)
    assert worker.is_alive()
    with store.opened() as db:
        store.end_override(db, first)
    worker.join(60)
    assert said['out'].split() == ['ran', stay_path(fleet, first)]


def stay_path(fleet, host):
    return str((fleet.root / host / '.pantheon-fleet' / 'work' / 'subagent-sa-real').resolve())


def test_a_dead_machine_is_replaced_by_the_scheduler(fleet, stay, monkeypatch):
    first = stay._place.host
    shell('echo kept > new.txt')
    wait_until(lambda: stay._kept is not None, timeout=60)
    monkeypatch.setattr(machines, 'DEAD_SECONDS', 2)
    fleet.helpers[first].kill()

    def given_up():
        placement.sweep()
        return placement.status('sa-real').host not in (None, first)
    wait_until(given_up, timeout=60)
    assert 'was not run' in shell('true')
    assert 'kept' in shell('cat new.txt') and stay._place.host != first


def test_a_running_command_is_stopped_only_when_there_is_another_machine(fleet, stay, monkeypatch):
    monkeypatch.setattr(remote, '_FINISH_S', 0)
    first = stay._place.host
    second = next(name for name in NAMES if name != first)
    fleet.close(second)
    said = {}
    worker = threading.Thread(target=lambda: said.update(out=shell('echo kept > new.txt; tail -f /dev/null')))
    worker.start()
    there = Path(stay_path(fleet, first))
    wait_until(lambda: (there / 'new.txt').exists(), timeout=60)
    fleet.close(first)
    worker.join(8)
    assert worker.is_alive(), 'with nowhere to go it is left to be paused'
    with store.opened() as db:
        store.end_override(db, second)
    worker.join(60)
    assert 'was stopped' in said['out'] and str(fleet.root / second) in said['out']
    assert shell('cat new.txt').strip() == 'kept'
    assert not there.exists()


def test_work_already_paused_still_comes_along(fleet, stay, monkeypatch):
    monkeypatch.setattr(placement, 'LEAVE_SECONDS', 0)
    first = stay._place.host
    shell('echo kept > new.txt')
    fleet.close(first)
    placement.sweep()
    assert placement.status('sa-real').state == 'paused'
    assert 'was not run' in shell('true')
    assert shell('cat new.txt').strip() == 'kept' and stay._place.host != first


def test_commands_sent_side_by_side_make_one_move(fleet, stay):
    shell('echo kept > new.txt')
    fleet.close(stay._place.host)
    said = []
    workers = [threading.Thread(target=lambda: said.append(shell('cat new.txt'))) for _ in range(3)]
    for worker in workers:
        worker.start()
    for worker in workers:
        worker.join(60)
    # None may run in the folder of the machine that was left, or in some parent of it.
    here = stay_path(fleet, stay._place.host)
    assert len(said) == 3 and all('was not run' in out and here in out for out in said), said
    assert shell('cat new.txt; pwd -P').split() == ['kept', here]


def test_a_command_cut_off_by_anothers_move_says_so(fleet, stay):
    first = stay._place.host
    said = {}
    worker = threading.Thread(target=lambda: said.update(out=shell('echo kept > new.txt; tail -f /dev/null')))
    worker.start()
    wait_until(lambda: (Path(stay_path(fleet, first)) / 'new.txt').exists(), timeout=60)
    fleet.close(first)
    assert 'was not run' in shell('true')
    worker.join(60)
    assert 'was stopped' in said['out'] and stay_path(fleet, stay._place.host) in said['out']
    assert shell('cat new.txt').strip() == 'kept'


def background(fleet):
    """A process started with ``background=true``: its pid, once it runs."""
    from tools.terminal_tool import terminal_tool
    said = fleet.root / 'pid'
    begun = json.loads(terminal_tool(command=f'echo $$ > {said}.new; mv {said}.new {said}; exec sleep 240',
                                     task_id='sa-real', background=True))
    wait_until(said.exists, timeout=60)
    return begun['session_id'], int(said.read_text(encoding='utf-8'))


def test_a_background_process_does_not_stay_on_the_machine_that_is_left(fleet, stay):
    from terminal_backends.process_registry import process_registry
    session, pid = background(fleet)
    assert psutil.pid_exists(pid)
    fleet.close(stay._place.host)
    shell('true')
    wait_until(lambda: not psutil.pid_exists(pid), timeout=20)
    assert process_registry.get(session).exited


def test_a_wanted_machine_is_cleared_of_background_processes_while_the_subagent_only_thinks(fleet, stay, monkeypatch):
    from terminal_backends.process_registry import process_registry
    monkeypatch.setattr(remote, '_FINISH_S', 1.0)
    session, pid = background(fleet)
    for name in NAMES:
        fleet.close(name)
    wait_until(lambda: psutil.Process(pid).status() == psutil.STATUS_STOPPED, timeout=40)
    with store.opened() as db:
        # Only its own: with another one free, the next look at the process would move the work there.
        store.set_override(db, stay._place.host, 0, available=True, until=None, who='test', words='open')
    wait_until(lambda: psutil.Process(pid).status() != psutil.STATUS_STOPPED, timeout=40)
    assert not process_registry.get(session).exited


def test_a_frozen_background_process_ends_at_the_first_request(fleet, stay, monkeypatch):
    from terminal_backends import fleet as backend
    monkeypatch.setattr(remote, '_FINISH_S', 1.0)
    _, pid = background(fleet)
    for name in NAMES:
        fleet.close(name)
    wait_until(lambda: psutil.Process(pid).status() == psutil.STATUS_STOPPED, timeout=40)
    scripts = []
    # Its last step is taken out, so only a process that heard the request to end is gone.
    backend.end_background(stay._place.run, lambda script: scripts.append(script) or stay._run(
        script.replace('kill -KILL', ': kill -KILL'), label=''))
    assert scripts
    wait_until(lambda: not psutil.pid_exists(pid), timeout=20)


def test_an_end_during_a_move_still_brings_the_work_home(fleet, stay, monkeypatch):
    """The poller of a background process moves the work too, so a move can be under way when the subagent ends."""
    from terminal_backends import fleet as backend
    shell('echo more >> a.txt && git -c user.name=t -c user.email=t@t commit -qam work')
    arriving, go_on = threading.Event(), threading.Event()
    prepare = remote_worktree.prepare

    def slowly(*args, **given):
        arriving.set()
        go_on.wait(60)
        return prepare(*args, **given)
    monkeypatch.setattr(remote_worktree, 'prepare', slowly)
    fleet.close(stay._place.host)
    said = {}
    mover = threading.Thread(target=shell, args=('true',))
    ender = threading.Thread(target=lambda: said.update(home=stay.end()))
    mover.start()
    assert arriving.wait(60)
    ender.start()
    ender.join(3)
    go_on.set()
    mover.join(90)
    ender.join(90)
    assert git(stay.repo, 'show', f"{said['home']['branch']}:a.txt") == 'base\nmore'
    assert not backend._routes


def test_an_ended_subagent_leaves_no_process_and_takes_no_new_place(fleet, stay):
    from terminal_backends.process_registry import process_registry
    session, pid = background(fleet)
    late = process_registry.get(session).env_ref
    stay.end()
    wait_until(lambda: not psutil.pid_exists(pid), timeout=20)
    assert process_registry.get(session).exited
    assert late.execute('true')['returncode'] != 0
    assert placement.status('sa-real').state == 'ended'


def test_execute_code_does_not_try_for_a_kernel_the_helper_would_end(fleet, stay, monkeypatch):
    from tools import code_kernel_remote
    from tools.code_execution_tool import execute_code
    tried = []
    monkeypatch.setattr(code_kernel_remote, '_acquire_remote_kernel',
                        lambda *_, **__: tried.append(1) or (None, False, False, False))
    said = json.loads(execute_code('print(6 * 7)', task_id='sa-real'))
    assert said['status'] == 'success' and said['output'].strip() == '42'
    assert not tried
