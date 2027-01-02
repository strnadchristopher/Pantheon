"""Runs on the job's host, sent over ssh to a stock ``python3`` (3.9 on the Mac): start, status, stop, probe.

A job gets its own supervisor there. It stops the job at ``stop_at`` by itself, so the user's evening does not depend
on the gateway or the network being up."""
import base64
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time

GRACE = 30

SUPERVISOR = """
import json, os, signal, subprocess, sys, time
run = sys.argv[1]; spec = json.load(open(run + '/spec.json'))
def nicer():
    os.nice(10)
log = open(run + '/log', 'ab', buffering=0)
job = subprocess.Popen(['bash', '-lc', spec['command']], stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                       start_new_session=True, preexec_fn=nicer, env=dict(os.environ, COMPUTE_JOB=spec['job']))
def tell(sig):
    try: os.killpg(job.pid, sig)
    except (ProcessLookupError, PermissionError): pass
reason = 'exit'
while job.poll() is None:
    if os.path.exists(run + '/stop'): reason = 'stopped'
    elif time.time() >= spec['stop_at']: reason = 'window'
    if reason != 'exit':
        tell(signal.SIGTERM)
        try: job.wait(GRACE)
        except subprocess.TimeoutExpired: pass
        break
    time.sleep(0.5)
if reason != 'exit':
    tell(signal.SIGKILL)
code = job.wait()
with open(run + '/end.tmp', 'w') as out: json.dump({'code': code, 'reason': reason}, out)
os.replace(run + '/end.tmp', run + '/end.json')
""".replace('GRACE', str(GRACE))


def root():
    return Path.home() / '.cache' / 'compute-scheduler'


def output(*args):
    try:
        return subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding='utf-8',
                              errors='replace', timeout=5, check=False).stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        return ''


def alive(run):
    try:
        pid = (run / 'pid').read_text(encoding='utf-8-sig')
    except OSError:
        return False
    return str(run) in output('ps', '-ww', '-o', 'command=', '-p', pid)  # a reused pid is another program


def status(run):
    if not run.is_dir():
        return {'state': 'none'}
    log, end = run / 'log', run / 'end.json'
    running = alive(run)  # before the end file: a run that ends in between has written it
    found = {'state': 'gone', 'tail': '', 'quiet': 0}
    if log.exists():
        with log.open('rb') as handle:
            handle.seek(max(0, log.stat().st_size - 1500))
            found['tail'] = handle.read().decode('utf-8', 'replace')
        found['quiet'] = max(0, time.time() - log.stat().st_mtime)
    if end.exists():
        found.update(json.loads(end.read_text(encoding='utf-8-sig')), state='ended')
    elif running:
        found['state'] = 'running'
    return found


def start(run, spec):
    try:
        run.mkdir(parents=True)
    except FileExistsError:
        return status(run)  # the answer to an earlier start was lost
    (run / 'spec.json').write_text(json.dumps(spec), encoding='utf-8')
    (run / 'spec.json').chmod(0o600)
    (run / 'supervise.py').write_text(SUPERVISOR, encoding='utf-8')
    child = subprocess.Popen([sys.executable, '-I', str(run / 'supervise.py'), str(run)], stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             # detached-spawn: ok -- the supervisor outlives this ssh call and ends the job at stop_at
                             start_new_session=True, cwd=str(Path.home()))
    (run / 'pid').write_text(str(child.pid), encoding='utf-8')
    for old in root().iterdir():  # a finished run is kept a week for its log
        if (old / 'end.json').exists() and time.time() - (old / 'end.json').stat().st_mtime > 7 * 86400:
            shutil.rmtree(old, ignore_errors=True)
    return {'state': 'running', 'tail': '', 'quiet': 0}


def stop(run):
    if not run.is_dir():
        return {'state': 'none'}
    (run / 'stop').touch()
    until = time.time() + GRACE + 5
    while time.time() < until and alive(run) and not (run / 'end.json').exists():
        time.sleep(0.25)
    return status(run)


def hyprland():
    runtime = Path(os.environ.get('XDG_RUNTIME_DIR') or f'/run/user/{os.getuid()}')  # windows-footgun: ok -- runs on Linux and Mac hosts
    try:
        newest = max((runtime / 'hypr').iterdir(), key=lambda item: item.stat().st_mtime)
    except (OSError, ValueError):
        return {}
    os.environ.update(XDG_RUNTIME_DIR=str(runtime), HYPRLAND_INSTANCE_SIGNATURE=newest.name)
    # A fullscreen window on any screen, focused or not. The same rule as ``_fullscreen`` in ``gateway/fleet/metrics.py``.
    try:
        monitors, workspaces = (json.loads(output('hyprctl', question, '-j') or '[]') for question in ('monitors', 'workspaces'))
    except ValueError:
        monitors, workspaces = [], []
    shown = {monitor[kind]['name'] for monitor in monitors for kind in ('activeWorkspace', 'specialWorkspace')}
    return {'cursor': output('hyprctl', 'cursorpos'),
            'fullscreen': any(workspace['hasfullscreen'] and workspace['name'] in shown for workspace in workspaces)}


def probe():
    """What the user is doing with this computer. Window titles and program names never leave it."""
    found = {'locked': bool(output('pgrep', '-x', 'hyprlock')), 'gpu_busy': False, **hyprland(),
             'disk_free': shutil.disk_usage(Path.home()).free}
    for card in Path('/sys/class/drm').glob('card[0-9]/device/gpu_busy_percent'):
        try:
            found['gpu_busy'] = found['gpu_busy'] or int(card.read_text(encoding='utf-8-sig')) >= 40
        except (OSError, ValueError):
            continue
    # The host's own say over its GPU (a model server's off switch, a lease): exit 0 means a job may have it.
    gate = Path.home() / '.config' / 'compute-scheduler' / 'gpu-free'
    if os.access(gate, os.X_OK):
        try:
            found['gpu_held'] = subprocess.run([str(gate)], stdin=subprocess.DEVNULL, capture_output=True,
                                               timeout=8, check=False).returncode != 0
        except (OSError, subprocess.TimeoutExpired):
            found['gpu_held'] = True
    return found


def main():
    request = json.loads(base64.b64decode(sys.argv[1]))
    run = root() / request.get('run', '')
    if request['do'] == 'probe':
        answer = probe()
    elif request['do'] == 'start':
        answer = start(run, request['spec'])
    else:
        answer = {'status': status, 'stop': stop}[request['do']](run)
    print(json.dumps(answer))


if __name__ == '__main__':
    main()
