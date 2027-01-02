"""Runs one job on its machine and writes down how it ended. ``python3 supervisor.py <run folder>``.

It is a process of its own, so the helper can stop, crash or be upgraded while the job goes on. The run folder:
``spec.json`` ``stdin`` ``want`` (run, pause, cancel) come from the helper; ``begun`` ``leader`` ``state`` ``out`` ``err``
``end.json`` from here. ``lock`` is held for as long as this process lives, which is how the helper knows that it does.
A machine that shuts down ends this process without an ``end.json``: the helper then reports the job as lost."""
from __future__ import annotations

import json
import os
from pathlib import Path
import select
import shutil
import signal
import subprocess
import sys
import time

MARK = 'PANTHEON_JOB'
CHECK_SECONDS = 0.5
CANCEL_GRACE = 10
# What a job gets of the helper's own environment. A list of what may pass, because this file runs alone on a machine
# without Pantheon, where ``build_subprocess_env`` does not exist. Anything else a job needs, its caller sends.
INHERITED = frozenset(('PATH', 'HOME', 'USER', 'LOGNAME', 'SHELL', 'TMPDIR', 'TZ', 'LANG', 'LANGUAGE', 'SSH_AUTH_SOCK',
                       'DBUS_SESSION_BUS_ADDRESS', 'DISPLAY', 'WAYLAND_DISPLAY'))
INHERITED_PREFIXES = ('LC_', 'XDG_')
LEFTOVER_GRACE = 2  # `exec > >(tee log)`: the tee still writes when its shell has ended


def write(path, text, durable=False):
    """Whole or not at all, also when the machine stops in the middle."""
    new = path.with_name(path.name + '.new')
    with open(new, 'w', encoding='utf-8') as handle:
        handle.write(text)
        if durable:
            handle.flush()
            os.fsync(handle.fileno())
    os.replace(new, path)
    if durable:
        folder = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(folder)
        finally:
            os.close(folder)


def boot_id():
    try:
        return Path('/proc/sys/kernel/random/boot_id').read_text(encoding='utf-8-sig').strip()
    except OSError:
        return subprocess.run(['/usr/sbin/sysctl', '-n', 'kern.bootsessionuuid'], capture_output=True, text=True, encoding='utf-8', errors='replace',
                              timeout=10, check=False).stdout.strip()


def born(pid):
    """When *pid* started: a reused pid has another answer. Empty when there is no such process."""
    return subprocess.run(['ps', '-o', 'lstart=', '-p', str(pid)], capture_output=True, text=True, encoding='utf-8', errors='replace',
                          env={'LC_ALL': 'C'}, timeout=10, check=False).stdout.strip()


def job_env(spec):
    kept = {name: value for name, value in os.environ.items() if name in INHERITED or name.startswith(INHERITED_PREFIXES)}
    return {**kept, **spec['env'], MARK: spec['job']}


def _marked(job):
    """Linux: processes that inherited the job's mark, however far they detached."""
    mark, found = f'{MARK}={job}'.encode(), set()
    for entry in os.scandir('/proc') if os.path.isdir('/proc/self') else ():
        if entry.name.isdigit():
            try:
                with open(f'/proc/{entry.name}/environ', 'rb') as handle:
                    if mark in handle.read().split(b'\0'):
                        found.add(int(entry.name))
            except OSError:
                continue
    return found


def members(job, leader):
    """Every live process of the job: the leader, its descendants, their process groups, and what carries the mark."""
    rows = []
    for line in subprocess.run(['ps', '-A', '-o', 'pid=,ppid=,pgid=,stat='], capture_output=True, text=True, encoding='utf-8', errors='replace',
                               timeout=10, check=False).stdout.splitlines():
        pid, parent, group, stat = line.split(None, 3)
        if not stat.startswith('Z'):
            rows.append((int(pid), int(parent), int(group)))
    found, groups = _marked(job), {leader}
    before = None
    while before != (len(found), len(groups)):
        before = (len(found), len(groups))
        for pid, parent, group in rows:
            if pid == leader or parent in found or group in groups:
                found.add(pid)
            if pid in found and pid == group:
                groups.add(group)
    found.discard(os.getpid())
    return found & {pid for pid, _, _ in rows}


def signal_all(job, leader, *signals):
    pids = members(job, leader)
    for pid in pids:
        for number in signals:
            try:
                os.kill(pid, number)
            except (ProcessLookupError, PermissionError):
                break
    return pids


def stop_all(job, leader):
    """A process that forks while it is being stopped leaves a child behind: look again until nothing new shows."""
    seen = set()
    for _ in range(5):
        now = signal_all(job, leader, signal.SIGSTOP)
        if now <= seen:
            return
        seen |= now


def end_all(job, leader, reap=lambda: None):
    until = time.monotonic() + CANCEL_GRACE
    signal_all(job, leader, signal.SIGTERM, signal.SIGCONT)
    while members(job, leader) and time.monotonic() < until:
        reap()
        time.sleep(0.1)
    while signal_all(job, leader, signal.SIGKILL):  # windows-footgun: ok — runs on Linux and macOS only
        reap()
        time.sleep(0.05)


def _group_gone(leader):
    try:
        os.killpg(leader, 0)  # windows-footgun: ok — runs on Linux and macOS only
    except ProcessLookupError:
        return True
    except PermissionError:  # macOS says this of a group that holds only zombies
        return True
    return False


def end_leftovers(leader):
    """The job is over when its first process is. What it left in its group gets a moment to finish writing, then ends.
    A daemon that left the group on purpose (a build cache) stays, and writes nothing more into the result."""
    for number, seconds in ((0, LEFTOVER_GRACE), (signal.SIGTERM, 1), (signal.SIGKILL, 1)):  # windows-footgun: ok — runs on Linux and macOS only
        until = time.monotonic() + seconds
        if _group_gone(leader):
            return
        try:
            os.killpg(leader, number)  # windows-footgun: ok — runs on Linux and macOS only
        except (ProcessLookupError, PermissionError):
            return
        while time.monotonic() < until and not _group_gone(leader):
            time.sleep(0.01)


def sizes(run, spec):
    """Bytes that belong to the result: a stream that ran past its limit is cut there."""
    return {name: min((run / name).stat().st_size, spec['max_output']) if (run / name).exists() else 0
            for name in ('out', 'err')}


def finish(run, spec, state, reason=None, code=None, number=None):
    for name in ('out', 'err'):
        if (run / name).exists():
            with open(run / name, 'rb') as handle:
                os.fsync(handle.fileno())
    write(run / 'end.json', json.dumps({'state': state, 'reason': reason, 'code': code, 'signal': number,
                                        'ended': time.time(), **sizes(run, spec)}), durable=True)


def _over_limit(run, spec, ran):
    if spec['timeout'] is not None and ran >= spec['timeout']:
        return 'timeout'
    if any((run / name).exists() and (run / name).stat().st_size > spec['max_output'] for name in ('out', 'err')):
        return 'output'
    if shutil.disk_usage(run).free < spec['disk_min']:
        return 'disk'
    return None


def _wanted(run):
    try:
        return (run / 'want').read_text(encoding='utf-8-sig')
    except OSError:
        return 'run'


def _standing_still(run, spec):
    """The machine gave way to its person and holds this job's group (``room.py``)."""
    return spec.get('yields', True) and (run.parent.parent / 'holding').exists()


def _command(spec):
    """The job in its group. A program that is not there is found out first: the wrapper would call it exit code 1."""
    wrap, program = spec.get('wrap') or [], spec['argv'][0]
    found = shutil.which(program, path=job_env(spec).get('PATH'))
    return [*(wrap if found else []), *spec['argv']]


def _open_all(run, merge):
    out = open(run / 'out', 'ab', buffering=0)
    return open(run / 'stdin', 'rb'), out, subprocess.STDOUT if merge else open(run / 'err', 'ab', buffering=0)


def supervise(run):
    spec = json.loads((run / 'spec.json').read_text(encoding='utf-8-sig'))
    job = spec['job']
    folder = Path(spec['cwd'] or '~').expanduser()
    # From here on the job may have had an effect, so it is never started again.
    write(run / 'begun', json.dumps({'boot': boot_id(), 'at': time.time()}), durable=True)
    if not folder.is_dir():
        return finish(run, spec, 'failed', 'cwd')
    waking, wake = os.pipe()
    os.set_blocking(wake, False)
    os.set_blocking(waking, False)
    signal.signal(signal.SIGCHLD, lambda *_: None)  # the job ended: look at once  # windows-footgun: ok — runs on Linux and macOS only
    signal.set_wakeup_fd(wake, warn_on_full_buffer=False)
    os.nice(spec['nice'])
    stdin, out, err = _open_all(run, spec['merge'])
    try:
        child = subprocess.Popen(_command(spec), stdin=stdin, stdout=out, stderr=err, cwd=str(folder),
                                 # detached-spawn: ok — the supervisor ends the whole group, and the helper does if the supervisor died
                                 env=job_env(spec), start_new_session=True)
    except (OSError, ValueError, subprocess.SubprocessError):
        return finish(run, spec, 'failed', 'exec')
    write(run / 'leader', json.dumps({'pid': child.pid, 'born': born(child.pid)}))
    write(run / 'state', 'running')
    stopped, still, ran, last = False, False, 0.0, time.monotonic()
    while child.poll() is None:
        now = time.monotonic()
        ran, last = ran + (0 if stopped or still else now - last), now
        want = _wanted(run)
        reason = _over_limit(run, spec, ran)
        if want == 'cancel' or reason:
            end_all(job, child.pid, child.poll)
            child.wait(timeout=30)
            return finish(run, spec, 'limit' if reason and want != 'cancel' else 'cancelled',
                          reason if want != 'cancel' else None)
        was = stopped or still
        still = _standing_still(run, spec)
        if (want == 'pause') != stopped:
            stopped = not stopped
            if stopped:
                stop_all(job, child.pid)
            else:
                signal_all(job, child.pid, signal.SIGCONT)
        if (stopped or still) != was:
            write(run / 'state', 'paused' if stopped or still else 'running')
        select.select([waking], [], [], CHECK_SECONDS)
        try:
            while os.read(waking, 4096):
                pass
        except BlockingIOError:
            pass
    end_leftovers(child.pid)
    if any((run / name).exists() and (run / name).stat().st_size > spec['max_output'] for name in ('out', 'err')):
        return finish(run, spec, 'limit', 'output')
    code = child.returncode
    return finish(run, spec, 'exited', code=code if code >= 0 else None, number=-code if code < 0 else None)


if __name__ == '__main__':
    supervise(Path(sys.argv[1]))
