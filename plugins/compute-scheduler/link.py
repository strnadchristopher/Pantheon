"""Reaches a host: ``remote.py`` over ssh, or in a local process for a job that starts here (``lane verify``)."""
import base64
import json
import logging
from pathlib import Path
import subprocess
import sys

from terminal_backends.local import build_subprocess_env

logger = logging.getLogger(__name__)
_SCRIPT = Path(__file__).with_name('remote.py')
_SSH = ('ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=6', '-o', 'ServerAliveInterval=5')


def call(ssh, request):
    """The host's answer, or None when it cannot be reached. ``ssh`` None runs on this machine."""
    packed = base64.b64encode(json.dumps(request).encode()).decode()  # no remote shell re-parses it
    where = [sys.executable] if ssh is None else [*_SSH, ssh, 'python3']
    try:
        done = subprocess.run([*where, '-I', '-', packed], input=_SCRIPT.read_bytes(), capture_output=True, timeout=60, check=False,
                              env=build_subprocess_env() if ssh is None else None)  # a job here inherits this
        return json.loads(done.stdout) if done.returncode == 0 else None
    except (OSError, ValueError, subprocess.TimeoutExpired):
        logger.debug('compute host %s did not answer', ssh or 'here', exc_info=True)
        return None
