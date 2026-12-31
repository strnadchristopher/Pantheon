"""A place for a script: ``python -m plugins.compute-scheduler.hold --title NAME --feature cargo``.

It prints one line per answer and keeps the place for as long as the script that started it lives, however that ends:
``placed <host> <ssh name>``, ``waiting <why>``, ``none <why>`` when the wait is over, or ``unseen`` when no helper
reports, so the scheduler cannot know the machines and the script must choose for itself."""
import argparse
import os
import sys
import time
from uuid import uuid4

from . import placement

POLL_SECONDS = 1
ASK_SECONDS = 5
TOUCH_SECONDS = 60


def _why(placed):
    return '; '.join(f'{host}: {why}' for host, why in placed.refusals.items()) or placed.why


def _wait_for_place(ask, wait, client, alive, say):
    """The placement, or None when there was none in time or nobody waits for it any more."""
    end, told = time.monotonic() + wait, None
    while alive():
        placed = placement.request(ask, client=client)
        if placed.host and placement.started(ask['id']):
            return placed
        why = _why(placed)
        if time.monotonic() >= end:
            say(f'none {why}')
            return None
        if why != told:
            say(f'waiting {why}')
            told = why
        time.sleep(min(ASK_SECONDS, max(end - time.monotonic(), 0)))
    return None


def hold(ask, wait, client, alive, say):
    if not placement.sees_machines(client):
        say('unseen')
        return
    try:
        placed = _wait_for_place(ask, wait, client, alive, say)
        if placed is None:
            return
        say(f'placed {placed.host} {placed.ssh or placed.host}')
        touched = time.monotonic()
        while alive():
            time.sleep(POLL_SECONDS)
            if time.monotonic() - touched >= TOUCH_SECONDS:
                placement.status(ask['id'])
                touched = time.monotonic()
    finally:
        placement.release(ask['id'], client=client)


def main():
    parser = argparse.ArgumentParser(prog='hold')
    parser.add_argument('--title', required=True)
    parser.add_argument('--os')
    parser.add_argument('--feature', action='append', default=[])
    parser.add_argument('--cpu', type=int, default=1)
    parser.add_argument('--ram-gb', type=float, default=0)
    parser.add_argument('--disk-gb', type=float, default=0)
    parser.add_argument('--wait', type=float, default=600)
    args, parent = parser.parse_args(), os.getppid()
    ask = {'id': f'lane-{uuid4().hex[:12]}', 'kind': 'lane', 'title': args.title,
           'needs': {'os': args.os, 'features': args.feature, 'cpu': args.cpu, 'ram_gb': args.ram_gb, 'disk_gb': args.disk_gb}}
    try:
        hold(ask, args.wait, placement.fleet(), lambda: os.getppid() == parent, lambda line: print(line, flush=True))
    except KeyboardInterrupt:
        sys.exit(130)


if __name__ == '__main__':
    main()
