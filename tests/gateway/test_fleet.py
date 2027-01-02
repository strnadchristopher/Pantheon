"""A real helper process and a real hub, joined by a real socket that the test can cut."""
import asyncio
import contextlib
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import threading
import time

import pytest
from websockets.sync.client import connect

from gateway.fleet import hub, install, room, wire
from gateway.fleet.client import FleetClient, FleetError
from tests.waiting import wait_until

pytestmark = pytest.mark.skipif(sys.platform == 'win32', reason='helpers run on Linux and macOS')
REPO = Path(__file__).resolve().parents[2]
# Numbered lines, slowly enough that a cut lands in the middle.
COUNT = 'import sys,time\nfor i in range(3000):\n print("line %06d" % i, "x" * 200, flush=True)\n if i % 100 == 0: time.sleep(0.05)\n'
COUNTED = b''.join(b'line %06d %s\n' % (i, b'x' * 200) for i in range(3000))


class Wire:
    """Forwards bytes between the helper and the hub until it is cut."""

    def __init__(self, target):
        self.target, self.pairs, self.open = target, [], True
        self.server = socket.create_server(('127.0.0.1', 0))
        self.port = self.server.getsockname()[1]
        threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self):
        while True:
            try:
                near, _ = self.server.accept()
            except OSError:
                return
            try:
                if not self.open:
                    raise OSError
                far = socket.create_connection(('127.0.0.1', self.target))
            except OSError:
                near.close()
                continue
            self.pairs.append((near, far))
            for a, b in ((near, far), (far, near)):
                threading.Thread(target=self._copy, args=(a, b), daemon=True).start()

    @staticmethod
    def _copy(a, b):
        with contextlib.suppress(OSError):
            while data := a.recv(65536):
                b.sendall(data)
        for end in (a, b):
            with contextlib.suppress(OSError):
                end.shutdown(socket.SHUT_RDWR)

    def cut(self, stay=False):
        self.open = not stay
        for pair in self.pairs:
            for end in pair:
                with contextlib.suppress(OSError):
                    end.shutdown(socket.SHUT_RDWR)
        self.pairs = []


def free_port():
    with socket.create_server(('127.0.0.1', 0)) as found:
        return found.getsockname()[1]


class Fleet:
    def __init__(self, tmp):
        self.home, self.machine = tmp / 'home', tmp / 'machine'
        self.machine.mkdir()
        self.port = free_port()
        self.wire = Wire(self.port)
        config = install.register(self.home, 'box', '127.0.0.1', self.port)
        config.update(hub=f'ws://127.0.0.1:{self.wire.port}{wire.PATH}', disk_min=0, max_jobs=4, group='')  # never the real machine's groups
        (self.machine / 'helper.json').write_text(json.dumps(config), encoding='utf-8')
        self.client = FleetClient(self.home)
        self.hub = self.helper = None

    def start_hub(self):
        self.hub = hub.start(self.home)

    def start_helper(self):
        self.helper = subprocess.Popen([sys.executable, '-m', 'gateway.fleet.helper', str(self.machine)], cwd=REPO,
                                       env={**os.environ, 'PYTHONPATH': str(REPO)}, stderr=subprocess.DEVNULL)

    def connected(self):
        with contextlib.suppress(FleetError):
            return self.client.hosts()[0]['connected']
        return False

    def up(self):
        wait_until(self.connected, timeout=30)

    def run(self, script, **options):
        return self.client.start('box', [sys.executable, '-c', script], **options)['id']

    def result(self, job, stream='out'):
        found, data = self.client.wait(job, 60), b''
        while piece := self.client.read(job, stream, len(data)):
            data += piece
        assert found['final'] and found['complete'], found
        return found, data

    def close(self):
        with contextlib.suppress(FleetError):
            for job in self.client.jobs(open_only=True):
                self.client.cancel(job['id'])
                self.client.wait(job['id'], 20)
        if self.helper:
            self.helper.kill()
            self.helper.wait()
        if self.hub:
            self.hub.stop()
        self.wire.server.close()


@pytest.fixture
def fleet(tmp_path):
    found = Fleet(tmp_path)
    found.start_hub()
    found.start_helper()
    try:
        found.up()
        yield found
    finally:
        found.close()


def more_output(fleet, job, have):
    wait_until(lambda: fleet.client.job(job)['out'] > have, timeout=30)


def some_output(fleet, job):
    more_output(fleet, job, 0)


def test_output_is_whole_after_the_connection_drops_again_and_again(fleet, tmp_path):
    copy, enough = tmp_path / 'copy', tmp_path / 'enough'
    job = fleet.run(f'''import os,time
i = 0
with open({str(copy)!r}, 'wb') as copy:
    while not os.path.exists({str(enough)!r}):
        line = b'%d ' % i + os.urandom(500 + i % 700); i += 1
        copy.write(line); os.write(1, line)
        if i % 50 == 0: time.sleep(0.01)
''', max_output=2 ** 30)
    for _ in range(3):
        some_output(fleet, job)
        have = fleet.client.job(job)['out']
        fleet.wire.cut()
        more_output(fleet, job, have)
    enough.touch()
    found, data = fleet.result(job)
    assert (found['state'], found['code'], data == copy.read_bytes()) == ('exited', 0, True)


def test_a_job_gets_what_its_caller_sent_and_no_secret_of_the_helper(tmp_path, monkeypatch):
    monkeypatch.setenv('OPENROUTER_API_KEY', 'the-helper-has-this')
    monkeypatch.setenv('LC_TIME', 'C')
    fleet = Fleet(tmp_path)
    fleet.start_hub()
    fleet.start_helper()
    try:
        fleet.up()
        job = fleet.run('import json,os; print(json.dumps(dict(os.environ)))', env={'SENT': 'yes'})
        env = json.loads(fleet.result(job)[1])
    finally:
        fleet.close()
    assert 'OPENROUTER_API_KEY' not in env
    assert (env['SENT'], env['PATH'], env['LC_TIME'], env['PANTHEON_JOB']) == ('yes', os.environ['PATH'], 'C', job)


def test_a_job_ends_while_its_machine_is_away(fleet):
    job = fleet.run(COUNT)
    some_output(fleet, job)
    fleet.wire.cut(stay=True)
    end = fleet.machine / 'jobs' / job / 'end.json'
    wait_until(end.exists, timeout=30)
    assert not fleet.client.job(job)['final']
    fleet.wire.open = True
    assert fleet.result(job)[1] == COUNTED


def test_a_new_gateway_learns_what_ran_and_nothing_runs_twice(fleet, tmp_path):
    mark = tmp_path / 'ran'
    begin = f'open({str(mark)!r}, "a").write("once\\n")\n'
    job = fleet.run(begin + COUNT, repeat_safe=True)
    some_output(fleet, job)
    fleet.hub.stop()
    with pytest.raises(FleetError, match='hub_down'):
        fleet.client.job(job)
    fleet.start_hub()
    fleet.up()
    assert fleet.client.start('box', ['false'], job=job)['id'] == job
    found, data = fleet.result(job)
    assert (found['state'], found['repeat_safe'], data == COUNTED) == ('exited', True, True)
    assert mark.read_text(encoding='utf-8-sig') == 'once\n'


def test_a_job_recorded_while_the_machine_was_away_starts_once_it_is_back(fleet):
    fleet.wire.cut(stay=True)
    wait_until(lambda: not fleet.connected(), timeout=30)
    kept, dropped = fleet.run('print("hi")'), fleet.run('print("no")')
    assert fleet.client.job(kept)['state'] == 'pending'
    assert fleet.client.cancel(dropped)['state'] == 'cancelled'
    fleet.wire.open = True
    assert fleet.result(kept)[1] == b'hi\n'
    assert not (fleet.machine / 'jobs' / dropped).exists()


def test_a_job_outlives_a_killed_helper(fleet):
    job = fleet.run(COUNT)
    some_output(fleet, job)
    fleet.helper.kill()
    fleet.helper.wait()
    fleet.start_helper()
    found, data = fleet.result(job)
    assert (found['state'], data == COUNTED) == ('exited', True)


def test_a_job_whose_supervisor_died_is_reported_lost_and_leaves_nothing_running(fleet):
    job = fleet.run('import os,time\nprint(os.getpid(), flush=True)\ntime.sleep(600)')
    some_output(fleet, job)
    pid = int(fleet.client.read(job))
    parent = int(subprocess.run(['ps', '-o', 'ppid=', '-p', str(pid)], capture_output=True, text=True, encoding='utf-8', timeout=10,
                                check=True).stdout)
    os.kill(parent, signal.SIGKILL)  # windows-footgun: ok — the helper runs on Linux and macOS only
    found, data = fleet.result(job)
    assert (found['state'], found['reason'], int(data)) == ('lost', 'vanished', pid)
    with pytest.raises(ProcessLookupError):
        os.kill(pid, 0)  # windows-footgun: ok — the helper runs on Linux and macOS only


def test_pause_stops_the_clock_and_the_children_and_cancel_ends_them(fleet):
    script = 'import subprocess,sys\nsubprocess.run([sys.executable, "-c", "import time\\nwhile 1: print(1, flush=True); time.sleep(0.01)"])'
    job = fleet.run(script)
    some_output(fleet, job)
    fleet.client.pause(job)
    wait_until(lambda: fleet.client.job(job)['state'] == 'paused', timeout=20)
    out = fleet.machine / 'jobs' / job / 'out'
    size = out.stat().st_size
    assert fleet.client.wait(job, 1, after={'out': size, 'err': 0})['out'] == size
    fleet.client.resume(job)
    more_output(fleet, job, size)
    fleet.client.cancel(job)
    assert fleet.result(job)[0]['state'] == 'cancelled'


def test_a_job_that_gives_way_stops_its_clock_and_one_that_stays_runs_on(fleet):
    loop = 'import time\nwhile 1: print(1, flush=True); time.sleep(0.01)'
    (fleet.machine / 'holding').touch()
    yields, stays = fleet.run('import time\ntime.sleep(2)', timeout=3), fleet.run(loop, yields=False)
    wait_until(lambda: fleet.client.job(yields)['state'] == 'paused', timeout=20)
    some_output(fleet, stays)
    assert fleet.client.job(stays)['state'] == 'running'
    (fleet.machine / 'holding').unlink()
    assert fleet.result(yields)[0]['state'] == 'exited'


def test_the_group_freezes_whole_goes_on_and_can_be_killed_frozen(tmp_path):
    mine = room.Room(f'panthtest{os.getpid()}')
    if not mine.works:
        pytest.skip('no systemd user session here')
    count = tmp_path / 'count'
    script = f'i=0; while :; do i=$((i+1)); echo $i >{count}; sleep 0.02; done'
    job = subprocess.Popen([*mine.wrap(True), 'bash', '-c', script])
    try:
        wait_until(lambda: count.exists() and count.read_text(encoding='utf-8-sig').strip(), timeout=10)
        assert mine.hold(True)
        time.sleep(0.2)
        before = count.read_text(encoding='utf-8-sig')
        time.sleep(0.3)
        assert count.read_text(encoding='utf-8-sig') == before
        assert not mine.hold(False)
        wait_until(lambda: count.read_text(encoding='utf-8-sig') not in ('', before), timeout=10)
        mine.hold(True)
        job.kill()
        assert job.wait(10) == -signal.SIGKILL  # windows-footgun: ok — runs on Linux only
    finally:
        mine.hold(False)
        job.kill()
        job.wait(10)
        subprocess.run(['systemctl', '--user', 'stop', f'panthtest{os.getpid()}.slice'], timeout=20, check=False)


def test_limits_failures_and_streams(fleet):
    assert fleet.result(fleet.run('import time\ntime.sleep(60)', timeout=1))[0]['reason'] == 'timeout'
    found, data = fleet.result(fleet.run('while 1: print("y" * 1000)', max_output=300_000))
    assert (found['reason'], len(data)) == ('output', 300_000)
    assert fleet.client.wait(fleet.client.start('box', ['/no/such/program'])['id'], 20)['reason'] == 'exec'
    assert fleet.client.wait(fleet.run('', cwd='/no/such/folder'), 20)['reason'] == 'cwd'
    job = fleet.run('import sys\nsys.stdout.write(sys.stdin.read())\nsys.stderr.write("e")\nsys.exit(3)', stdin=b'in\x00put')
    assert (fleet.result(job)[1], fleet.result(job, 'err')[1], fleet.client.job(job)['code']) == (b'in\x00put', b'e', 3)


def test_a_draining_machine_refuses_until_told_otherwise(fleet):
    fleet.client.drain('box', True)
    wait_until(lambda: fleet.client.hosts()[0]['refusing'] == ['draining'], timeout=20)
    found = fleet.client.wait(fleet.run('print(1)'), 20)
    assert (found['state'], found['reason']) == ('rejected', 'draining')
    fleet.client.drain('box', False)
    assert fleet.result(fleet.run('print(1)'))[1] == b'1\n'


def test_an_abandoned_job_is_killed_when_its_machine_returns(fleet):
    job = fleet.run('import os,time\nprint(os.getpid(), flush=True)\ntime.sleep(600)')
    some_output(fleet, job)
    pid = int(fleet.client.read(job))
    fleet.wire.cut(stay=True)
    wait_until(lambda: not fleet.connected(), timeout=30)
    assert fleet.client.abandon(job)['state'] == 'abandoned'
    fleet.wire.open = True
    wait_until(lambda: not (fleet.machine / 'jobs' / job).exists(), timeout=40)
    with pytest.raises(ProcessLookupError):
        os.kill(pid, 0)  # windows-footgun: ok — the helper runs on Linux and macOS only


@pytest.mark.parametrize('host', ['box', 'stranger'])
def test_a_peer_without_the_secret_learns_and_gets_nothing(fleet, host):
    with connect(f'ws://127.0.0.1:{fleet.port}{wire.PATH}') as ws:
        ws.send(json.dumps({'type': 'hello', 'host': host, 'nonce': wire.nonce(), 'protocol': [1, 1]}))
        assert set(json.loads(ws.recv(timeout=10))) == {'type', 'nonce', 'protocol', 'proof'}
        ws.send(json.dumps({'type': 'auth', 'proof': 'f' * 64}))
        with pytest.raises(Exception) as closed:
            ws.recv(timeout=10)
    assert closed.value.rcvd.code == wire.CLOSE_REFUSED
    assert fleet.connected()


def test_a_helper_takes_no_orders_from_a_hub_that_lacks_its_secret(tmp_path):
    from gateway.fleet import helper

    class Impostor:
        sent = []

        async def send(self, text):
            self.sent.append(json.loads(text)['type'])

        async def recv(self):
            return json.dumps({'type': 'challenge', 'nonce': wire.nonce(), 'protocol': 1, 'proof': 'f' * 64})

    with pytest.raises(helper.Refused):
        asyncio.run(helper.shake(Impostor(), {'host': 'box', 'secret': 'a' * 64}))
    assert Impostor.sent == ['hello']


@pytest.mark.parametrize(('address', 'allowed'), [('127.0.0.1', True), ('100.67.32.13', True), ('0.0.0.0', False),
                                                  ('192.168.1.5', False), ('8.8.8.8', False)])
def test_the_hub_listens_only_on_loopback_or_the_tailnet(address, allowed):
    assert hub.allowed_address(address) is allowed


def test_without_registered_machines_there_is_no_hub(tmp_path):
    assert hub.start(tmp_path) is None


def test_a_queued_job_runs_through_the_real_helper_and_its_result_comes_back(fleet, monkeypatch):
    from importlib import import_module
    link, store, watcher = (import_module(f'plugins.compute-scheduler.{name}') for name in ('link', 'store', 'watcher'))
    monkeypatch.setenv('HERMES_HOME', str(fleet.home))

    def queue(db, command, **fields):
        return store.add(db, time.time(), title='Job', host='haiku', command=command, resources='["cpu"]', seconds=60, fallback='wait',
                         owner='chat', **fields)
    with store.opened() as db:
        jobs = [queue(db, 'echo "hello $COMPUTE_JOB"'), queue(db, 'echo bad >&2; exit 3'), queue(db, 'sleep 600')]

        def look():
            watcher.tick(db, time.time(), link.Helpers(fleet.client, {'haiku': 'box'}))
            return [store.job(db, job)['state'] for job in jobs]
        assert look() == ['running'] * 3
        fleet.hub.stop()
        assert look() == ['running'] * 3, 'a restarting hub says nothing about a job'
        fleet.start_hub()
        fleet.up()
        store.cancel(db, jobs[2], time.time(), 'its agent')
        wait_until(lambda: look() == ['done', 'failed', 'cancelled'], timeout=40)
        tails = [store.job(db, job)['tail'] for job in jobs]  # a login shell may say something of its own first
        assert tails[0].endswith(f'hello {jobs[0]}\n') and tails[1].endswith('bad\n')
        assert (fleet.home / 'fleet' / 'jobs' / f'{jobs[0]}-1' / 'out').is_file()
