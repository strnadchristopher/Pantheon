"""Agents' work on a person's computer, held in one group of the system's: it gets the processor time, memory and disk speed
the person leaves over, and stands still, whole and at once, while a game or a call needs the machine.

Linux with a systemd user session only. Elsewhere ``wrap`` changes nothing and ``hold`` does nothing; there the scheduler
pauses each job by itself. Every job, and every build a script started over ssh (``scripts/lane-remote.sh``), is in
``<name>-jobs``, except what the user asked to run beside them or what works on their screen: that is in ``<name>-kept``."""
from __future__ import annotations

import os
from pathlib import Path
import subprocess
import sys

NAME = 'pantheon'  # scripts/lane-remote.sh and scripts/aside join the same groups
# The idle class gets a processor only when nothing else wants it. Memory above its mark is reclaimed from the group first.
# Disk speed is capped because a drive without an I/O scheduler, as NVMe drives are set up, has no priorities to give.
LIMITS = ('CPUWeight=idle', 'MemoryHigh=60%', 'IOReadBandwidthMax=/home 400M', 'IOWriteBandwidthMax=/home 200M')


def _run(*argv):
    try:
        return subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, timeout=10, check=False).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def _scope(group):
    return ['systemd-run', '--user', '--scope', '--quiet', '--collect', f'--slice={group}', '--']


class Room:
    def __init__(self, name=NAME):
        """No *name*: no groups, as on a computer that has none."""
        self.yields, self.stays = f'{name}-jobs.slice', f'{name}-kept.slice'
        user = os.getuid()  # windows-footgun: ok — runs on Linux and macOS only
        self._switch = Path(f'/sys/fs/cgroup/user.slice/user-{user}.slice/user@{user}.service/{name}.slice/{self.yields}/cgroup.freeze')
        self.works = bool(name) and sys.platform == 'linux' and _run(*_scope(self.yields), 'true')
        if self.works:
            for group in (self.yields, self.stays):
                for limit in LIMITS:  # one by one: a disk that takes no cap must not cost the others
                    _run('systemctl', '--user', 'set-property', '--runtime', group, limit)

    def wrap(self, yields):
        """What goes before a command so that it runs in its group."""
        return _scope(self.yields if yields else self.stays) if self.works else []

    def hold(self, still):
        """Everything that yields stands still, or goes on. True while it stands still."""
        if not self.works:
            return False
        try:
            self._switch.write_text('1' if still else '0', encoding='utf-8')
        except OSError:  # nothing runs there, so there is no such group
            return False
        return still
