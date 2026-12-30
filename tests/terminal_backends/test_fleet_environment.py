"""A placed subagent's tools run on its machine: here a stand-in for the helper that runs real processes, whose
connection the test can drop and which it can declare dead."""
import json
import subprocess
import sys
import threading
import time
import uuid

import pytest

from terminal_backends import fleet
from terminal_backends.fleet import FleetRoute
from tests.waiting import wait_until

pytestmark = pytest.mark.skipif(sys.platform == 'win32', reason='helpers run on Linux and macOS')


class Machine:
    """``FleetClient`` for one machine, per the contract's client API. While away, nothing new arrives from it."""

    def __init__(self):
        self.jobs, self.away, self.abandoned = {}, False, []

    def start(self, host, argv, *, job, stdin=b'', merge=False, timeout=None, env=None, label=''):
        if job in self.jobs:
            return
        proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                env={'PATH': '/usr/local/bin:/usr/bin:/bin', **(env or {})}, start_new_session=True)
        held = self.jobs[job] = {'host': host, 'proc': proc, 'out': b'', 'here': b'', 'state': 'running', 'argv': argv,
                                 'env': env}
        threading.Thread(target=self._feed, args=(proc, stdin), daemon=True).start()
        threading.Thread(target=self._pump, args=(held, timeout), daemon=True).start()

    @staticmethod
    def _feed(proc, data):
        try:
            proc.stdin.write(data)
            proc.stdin.close()
        except OSError:
            pass

    @staticmethod
    def _pump(held, timeout):
        timer = threading.Timer(timeout, lambda: (held.update(state='limit'), held['proc'].kill())) if timeout else None
        if timer:
            timer.start()
        while chunk := held['proc'].stdout.read1(65536):
            held['out'] += chunk
        held['proc'].wait()
        if timer:
            timer.cancel()
        held['state'] = 'exited' if held['state'] == 'running' else held['state']
        held['over'] = True

    def _status(self, job):
        held = self.jobs[job]
        final = False
        if not self.away:
            final = bool(held.get('over'))
            held['here'] = held['out']
        code = held['proc'].returncode
        return {'state': held['state'] if final else 'running', 'final': final, 'out': len(held['here']), 'err': 0,
                'reason': 'timeout' if held['state'] == 'limit' else None, 'host_connected': not self.away,
                'code': code if final and code >= 0 else None, 'signal': -code if final and code < 0 else None}

    def wait(self, job, timeout, after=None):
        deadline = time.monotonic() + min(timeout, 0.2 if after else timeout)
        while True:
            status = self._status(job)
            if status['final'] or (after and status['out'] > after['out']) or time.monotonic() > deadline:
                return status
            time.sleep(0.01)

    def read(self, job, stream='out', offset=0, limit=1 << 20):
        return self.jobs[job]['here'][offset:offset + limit]

    def forget(self, job):
        self.forgotten = [*getattr(self, 'forgotten', []), job]

    def cancel(self, job):
        self.jobs[job].update(state='cancelled')
        self.jobs[job]['proc'].kill()

    def abandon(self, job):
        self.abandoned.append(job)


@pytest.fixture
def machine():
    made = Machine()
    yield made
    for held in made.jobs.values():
        if held['proc'].poll() is None:
            held['proc'].kill()


@pytest.fixture
def placed(machine, tmp_path):
    """A task placed on the machine, whose directory there is *tmp_path*/there."""
    (tmp_path / 'there').mkdir()
    task, down = f'placed-{uuid.uuid4().hex[:8]}', threading.Event()
    fleet.bind(task, FleetRoute(machine, 'archie', str(tmp_path / 'there'), down=down.is_set))
    yield task, tmp_path / 'there', down
    from terminal_backends.lifecycle import cleanup_vm
    from tools.terminal_tool import clear_task_env_overrides
    cleanup_vm(task)
    clear_task_env_overrides(task)
    fleet.unbind(task)


def call(name, task, **args):
    from tools.registry import registry
    import tools.file_tools, tools.terminal_tool
    return json.loads(registry.dispatch(name, args, task_id=task))


def test_terminal_and_file_tools_of_a_placed_task_all_run_on_its_machine(placed, machine):
    task, there, _ = placed
    assert call('write_file', task, path='notes.txt', content='one\ntwo\n').get('error') is None
    assert (there / 'notes.txt').read_text() == 'one\ntwo\n'
    assert call('patch', task, path='notes.txt', old_string='two', new_string='three').get('error') is None
    assert 'three' in call('read_file', task, path='notes.txt')['content']
    before = len(machine.jobs)
    assert call('terminal', task, command='pwd; cat notes.txt')['output'].split() == [str(there), 'one', 'three']
    assert len(machine.jobs) > before
    assert {job['host'] for job in machine.jobs.values()} == {'archie'}


def test_nothing_of_this_hosts_environment_is_sent(placed, machine, monkeypatch):
    monkeypatch.setenv('ANTHROPIC_API_KEY', 'sk-canary-1')
    monkeypatch.setenv('SUDO_PASSWORD', 'canary-2')
    task, _, _ = placed
    call('terminal', task, command='env; sudo -n true')
    sent = repr([(job['argv'], job['env']) for job in machine.jobs.values()])
    assert machine.jobs and 'canary' not in sent


def test_a_dropped_connection_neither_ends_a_command_nor_loses_output(placed, machine):
    task, there, _ = placed
    call('terminal', task, command='true')
    result = {}
    worker = threading.Thread(target=lambda: result.update(call(
        'terminal', task, command='touch began; for i in $(seq 40); do echo line$i; sleep 0.05; done; touch ended')))
    worker.start()
    wait_until(lambda: (there / 'began').exists(), timeout=20)
    machine.away = True
    wait_until(lambda: (there / 'ended').exists(), timeout=30)
    assert worker.is_alive()
    machine.away = False
    worker.join(20)
    assert result['output'].split() == [f'line{i}' for i in range(1, 41)] and result['exit_code'] == 0


def test_a_command_on_a_machine_that_died_comes_back_as_maybe_run_in_part(placed, machine):
    task, there, down = placed
    call('terminal', task, command='true')
    result = {}
    worker = threading.Thread(target=lambda: result.update(call('terminal', task, command='touch began; sleep 25')))
    worker.start()
    wait_until(lambda: (there / 'began').exists(), timeout=20)
    machine.away = True
    down.set()
    worker.join(20)
    assert not worker.is_alive()
    assert 'It may have run in part' in result['output'] and result['exit_code'] == 125
    assert len(machine.abandoned) == 1


class HubDown(Exception):
    reason = 'hub_down'


def test_a_short_hub_outage_neither_ends_a_command_nor_loses_output(placed, machine, monkeypatch):
    monkeypatch.setattr(fleet, '_HUB_RETRY_S', 0.01)
    task, _, _ = placed
    call('terminal', task, command='true')
    failed = []

    def flaky(real):
        def ask(*args, **given):
            if failed.count(real.__name__) < 3:
                failed.append(real.__name__)
                raise HubDown('hub_down')
            return real(*args, **given)
        return ask
    for name in ('start', 'wait', 'read'):
        monkeypatch.setattr(machine, name, flaky(getattr(machine, name)))
    result = call('terminal', task, command='echo all of it')
    assert result['output'].strip() == 'all of it' and result['exit_code'] == 0
    assert {name: failed.count(name) for name in ('start', 'wait', 'read')} == {'start': 3, 'wait': 3, 'read': 3}


def test_the_hub_need_not_keep_output_that_was_read(placed, machine):
    task, _, _ = placed
    call('terminal', task, command='echo done')
    assert set(machine.forgotten) == set(machine.jobs)


def test_input_larger_than_one_job_may_carry_arrives_whole(placed, machine):
    task, there, _ = placed
    text = 'x' * 79 + '\n'
    assert call('write_file', task, path='big.txt', content=text * 60_000).get('error') is None
    assert (there / 'big.txt').read_text() == text * 60_000


def test_a_timed_out_command_is_stopped_by_its_machine(placed):
    task, _, _ = placed
    result = call('terminal', task, command='echo started; sleep 30', timeout=2)
    assert 'started' in result['output'] and result['exit_code'] == 124


def test_a_placed_task_without_a_route_never_runs_here(placed, tmp_path):
    task, _, _ = placed
    fleet.unbind(task)
    result = call('terminal', task, command=f'touch {tmp_path}/ran-here')
    assert result.get('error') and not (tmp_path / 'ran-here').exists()
