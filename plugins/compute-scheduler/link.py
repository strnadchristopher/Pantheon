"""Reaches a computer: through its helper (``gateway/fleet``) where it has one, else ``remote.py`` over ssh, or a local
process for a job that starts here (``lane verify``). Every way answers alike, and None means it cannot be reached."""
import base64
import json
import logging
from pathlib import Path
import subprocess
import sys
import time

from terminal_backends.local import build_subprocess_env

logger = logging.getLogger(__name__)
_SCRIPT = Path(__file__).with_name('remote.py')
_SSH = ('ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=6', '-o', 'ServerAliveInterval=5')
TAIL_BYTES = 1500
STOP_SECONDS = 35  # a job has ten to end by itself


def call(ssh, request):
    """``ssh`` None runs on this machine."""
    packed = base64.b64encode(json.dumps(request).encode()).decode()  # no remote shell re-parses it
    where = [sys.executable] if ssh is None else [*_SSH, ssh, 'python3']
    try:
        done = subprocess.run([*where, '-I', '-', packed], input=_SCRIPT.read_bytes(), capture_output=True, timeout=60, check=False,
                              env=build_subprocess_env() if ssh is None else None)  # a job here inherits this
        return json.loads(done.stdout) if done.returncode == 0 else None
    except (OSError, ValueError, subprocess.TimeoutExpired):
        logger.debug('compute host %s did not answer', ssh or 'here', exc_info=True)
        return None


_LIMITS = {'timeout': 'its time ran out', 'output': 'it printed more than it may', 'disk': 'the disk ran full'}


def _answer(job, tail):
    """A helper's job in the words of ``remote.py``."""
    found = {'tail': tail, 'quiet': 0 if job['state'] == 'paused' else job['quiet']}
    state, reason = job['state'], job['reason']
    if not job['final']:
        return {**found, 'state': 'running', 'paused': state == 'paused', 'keeps_time': True}
    if state == 'exited':
        return {**found, 'state': 'ended', 'reason': 'exit', 'code': job['code'] if job['code'] is not None else 128 + (job['signal'] or 0)}
    if state == 'cancelled':
        return {**found, 'state': 'ended', 'reason': 'stopped', 'code': None}
    if state == 'limit' and reason == 'timeout':
        return {**found, 'state': 'ended', 'reason': 'window', 'code': None}
    if state in ('limit', 'failed'):
        return {**found, 'state': 'ended', 'reason': 'limit', 'why': _LIMITS.get(reason, 'it could not be started'), 'code': None}
    return {**found, 'state': 'gone', 'why': 'the computer took no more work' if state == 'rejected' else None}


class Helpers:
    """``call`` for the computers whose helper is connected. A run stays with whoever started it.

    *expected*: this Pantheon has helpers. Then a hub that does not answer is restarting, and says nothing about a job."""

    def __init__(self, client, names, expected=True):
        self._client, self._names, self._up, self._away = client, names, {}, False
        try:
            self._up = {host['name']: host for host in client.hosts() if host['connected']} if client else {}
        except Exception as exc:  # health: allow BLE001 -- FleetError lives with the helper, which may not be installed
            if getattr(exc, 'reason', None) is None:
                raise
            self._client, self._away = None, expected

    def __call__(self, ssh, request):
        name = self._names.get(ssh)
        if name is not None and self._away:
            return None
        if self._client is None or name is None:
            return call(ssh, request)
        try:
            return self._ask(name, ssh, request)
        except Exception as exc:  # health: allow BLE001 -- as above
            if getattr(exc, 'reason', None) != 'unknown_job':
                if getattr(exc, 'reason', None) is None:
                    raise
                return None
            return call(ssh, request)  # an earlier release started it over ssh

    def _ask(self, name, ssh, request):
        if request['do'] == 'probe':
            return self._probe(name) if name in self._up else call(ssh, request)
        run = request['run']
        if request['do'] == 'start':
            if name not in self._up:
                return call(ssh, request)
            spec = request['spec']
            self._client.start(name, ['bash', '-lc', spec['command']], job=run, merge=True, env={'COMPUTE_JOB': spec['job']},
                               timeout=max(spec['stop_at'] - time.time(), 1), yields=spec.get('yields', True))
        job = self._client.cancel(run) if request['do'] == 'stop' else self._client.job(run)
        if request['do'] == 'stop' and not job['final'] and job['host_connected']:
            job = self._client.wait(run, STOP_SECONDS)
        if not job['host_connected'] and not job['final']:
            return None
        return _answer(job, self._client.read(run, 'out', max(0, job['out'] - TAIL_BYTES), TAIL_BYTES).decode('utf-8', 'replace'))

    def _probe(self, name):
        said = self._up[name]['metrics']
        person, gpu = said['person'] or {}, said['gpu'] or {}
        return {'locked': bool(person.get('locked')), 'gpu_busy': gpu.get('busy_percent', 0) >= 40, 'gpu_held': gpu.get('held') is True,
                'fullscreen': bool(person.get('fullscreen') or person.get('needed')), 'disk_free': said['disk_free'],
                'idle': person.get('idle_seconds')}
