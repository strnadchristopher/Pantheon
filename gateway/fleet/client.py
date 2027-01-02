"""What the rest of Pantheon calls to run something on another machine. Blocking: use ``asyncio.to_thread`` on a loop."""
from __future__ import annotations

import base64
import hashlib
import json
import os
from pathlib import Path
import socket
import uuid


class FleetError(Exception):
    """``unknown_host``, ``unknown_job``, ``not_final``, ``bad_request`` or ``hub_down``."""

    def __init__(self, reason):
        super().__init__(reason)
        self.reason = reason


def socket_path(home):
    """In the home, or in the user's private runtime folder when that path is too long for a socket."""
    path = Path(home).expanduser().resolve() / 'fleet' / 'hub.sock'
    if len(str(path).encode()) <= 100:
        return path
    short = hashlib.sha256(str(path).encode()).hexdigest()[:16]
    return Path(os.environ.get('XDG_RUNTIME_DIR') or Path.home() / '.cache') / f'pantheon-fleet-{short}' / 'hub.sock'


class FleetClient:
    def __init__(self, home):
        self._path = str(socket_path(home))

    def _ask(self, do, seconds=30, **given):
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as link:
                link.settimeout(seconds)
                link.connect(self._path)
                link.sendall(json.dumps({'do': do, **given}).encode() + b'\n')
                with link.makefile('rb') as answers:
                    answer = json.loads(answers.readline())
        except (OSError, ValueError) as exc:
            raise FleetError('hub_down') from exc
        if 'error' in answer:
            raise FleetError(answer['error'])
        return answer['ok']

    def hosts(self):
        return self._ask('hosts')

    def start(self, host, argv, *, job=None, stdin=b'', **options):
        """Returns once the job is recorded. Options: cwd, env, merge, repeat_safe, timeout, max_output, nice, label, yields."""
        return self._ask('start', host=host, argv=list(argv), job=job or uuid.uuid4().hex,
                         stdin=base64.b64encode(stdin).decode(), **options)

    def job(self, job):
        return self._ask('job', job=job)

    def jobs(self, host=None, open_only=False):
        return self._ask('jobs', host=host, open_only=open_only)

    def wait(self, job, timeout, after=None):
        return self._ask('wait', seconds=timeout + 30, job=job, timeout=timeout, after=after)

    def read(self, job, stream='out', offset=0, limit=1024 * 1024):
        return base64.b64decode(self._ask('read', job=job, stream=stream, offset=offset, limit=limit))

    def pause(self, job):
        return self._ask('want', job=job, what='pause')

    def resume(self, job):
        return self._ask('want', job=job, what='run')

    def cancel(self, job):
        return self._ask('want', job=job, what='cancel')

    def abandon(self, job):
        return self._ask('abandon', job=job)

    def drain(self, host, on):
        return self._ask('drain', host=host, on=on)

    def forget(self, job):
        return self._ask('forget', job=job)
