"""The helper on one machine: dials the hub, starts jobs, and sends back what they wrote. ``python3 -m fleet.helper <home>``.

Everything it knows is on disk under ``<home>/jobs``, so a new helper picks up where the last one stopped. Each job runs
under its own ``supervisor``; this process never owns one directly."""
from __future__ import annotations

import asyncio
import base64
import contextlib
import fcntl  # windows-footgun: ok — runs on Linux and macOS only
import json
import logging
import os
from pathlib import Path
import platform
import random
import shutil
import subprocess
import sys
import time

from websockets.asyncio.client import connect
from websockets.exceptions import WebSocketException

from . import metrics, room, supervisor, wire

logger = logging.getLogger('fleet.helper')
LOOK_SECONDS = 0.2           # while a job is open
YIELD_SECONDS = 2
KEEP_SECONDS = 7 * 86400
REFUSED_SECONDS = 60         # the hub does not know this machine: asking faster changes nothing


class Refused(Exception):
    """The peer is not the hub this machine belongs to, or does not accept this machine."""


class Jobs:
    """The jobs of this machine, read from disk every time: nothing here can go stale."""

    def __init__(self, home, disk_min, limit, group=room.NAME):
        self.home, self.folder = home, home / 'jobs'
        self.disk_min, self.limit = disk_min, limit
        self.folder.mkdir(parents=True, exist_ok=True, mode=0o700)
        self._children, self._ended = {}, {}
        self.room = room.Room(group)
        for half in self.folder.glob('.new-*'):  # written when the last helper stopped; never started
            shutil.rmtree(half, ignore_errors=True)

    def ids(self):
        return sorted(entry.name for entry in self.folder.iterdir() if wire.JOB_ID.fullmatch(entry.name))

    @property
    def draining(self):
        return (self.home / 'draining').exists()

    def drain(self, on):
        if on:
            (self.home / 'draining').touch()
        else:
            with contextlib.suppress(FileNotFoundError):
                (self.home / 'draining').unlink()

    def hold(self, still):
        """Give way to the person, or go on. The supervisors stop their clocks by the file."""
        mark = self.home / 'holding'
        if self.room.hold(still):
            mark.touch()
        else:
            with contextlib.suppress(FileNotFoundError):
                mark.unlink()

    def refusing(self):
        active = sum(self.status(job)['state'] in wire.OPEN_STATES for job in self.ids())
        return [reason for reason, holds in (
            ('draining', self.draining),
            ('disk_low', shutil.disk_usage(self.folder).free < self.disk_min),
            ('full', active >= self.limit)) if holds]

    def _alive(self, run):
        """The supervisor holds the lock for as long as it lives."""
        child = self._children.get(run.name)
        if child is not None and child.poll() is not None:
            del self._children[run.name]
        with open(run / 'lock', 'a', encoding='utf-8') as handle:
            try:
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return True
        return False

    def _launch(self, run):
        with open(run / 'lock', 'a', encoding='utf-8') as handle:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            os.set_inheritable(handle.fileno(), True)
            self._children[run.name] = subprocess.Popen(
                [sys.executable, '-I', '-S', supervisor.__file__, str(run)], stdin=subprocess.DEVNULL,
                # detached-spawn: ok — a job outlives the helper that started it
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, pass_fds=[handle.fileno()], start_new_session=True)

    def start(self, frame):
        """The same id twice is answered with the job there is."""
        job = frame['job']
        run = self.folder / job
        if not wire.JOB_ID.fullmatch(job) or run.exists():
            return
        refusing = self.refusing()
        new = self.folder / f'.new-{job}'
        shutil.rmtree(new, ignore_errors=True)
        new.mkdir(mode=0o700)
        spec = {key: frame[key] for key in ('job', 'argv', 'cwd', 'env', 'merge', 'repeat_safe', 'timeout', 'max_output',
                                            'nice', 'label')}
        spec['yields'] = frame.get('yields', True)
        spec['wrap'] = self.room.wrap(spec['yields'])
        (new / 'stdin').write_bytes(b'' if refusing else base64.b64decode(frame['stdin']))
        supervisor.write(new / 'spec.json', json.dumps({**spec, 'disk_min': self.disk_min // 2, 'at': time.time()}), durable=True)
        if refusing:
            supervisor.finish(new, spec, 'rejected', refusing[0])
        os.rename(new, run)
        if not refusing:
            self._launch(run)

    def recover(self):
        """At helper start: a job whose supervisor never got to begin it has done nothing yet, so it may start now."""
        for job in self.ids():
            run = self.folder / job
            if not self._alive(run) and not (run / 'begun').exists() and not (run / 'end.json').exists():
                self._launch(run)

    def want(self, job, what):
        run = self.folder / job
        if run.is_dir() and supervisor._wanted(run) != 'cancel':
            supervisor.write(run / 'want', what)

    def forget(self, job):
        run = self.folder / job
        if wire.JOB_ID.fullmatch(job) and (run / 'end.json').exists():
            shutil.rmtree(run, ignore_errors=True)
            self._ended.pop(job, None)

    def tidy(self):
        for job in self.ids():
            if self.status(job)['state'] in wire.FINAL_STATES and time.time() - self.status(job)['ended'] > KEEP_SECONDS:
                self.forget(job)

    def _lost(self, run, spec):
        """It began, nobody watches it, and it left no result: say so, and leave nothing of it running."""
        begun = json.loads((run / 'begun').read_text(encoding='utf-8-sig'))
        rebooted = begun['boot'] != supervisor.boot_id()
        if not rebooted:
            with contextlib.suppress(OSError, ValueError):
                leader = json.loads((run / 'leader').read_text(encoding='utf-8-sig'))
                if leader['born'] and supervisor.born(leader['pid']) == leader['born']:
                    supervisor.end_all(run.name, leader['pid'])
        supervisor.finish(run, spec, 'lost', 'rebooted' if rebooted else 'vanished')

    def status(self, job):
        if job in self._ended:
            return self._ended[job]
        run = self.folder / job
        spec = json.loads((run / 'spec.json').read_text(encoding='utf-8-sig'))
        alive = self._alive(run)  # before end.json: a supervisor writes that, then goes
        if not alive and (run / 'begun').exists() and not (run / 'end.json').exists():
            self._lost(run, spec)
        started = None
        with contextlib.suppress(OSError, ValueError):
            started = json.loads((run / 'begun').read_text(encoding='utf-8-sig'))['at']
        found = {'job': job, 'repeat_safe': spec['repeat_safe'], 'label': spec['label'], 'started': started,
                 'reason': None, 'code': None, 'signal': None, 'ended': None}
        if (run / 'end.json').exists():
            found.update(json.loads((run / 'end.json').read_text(encoding='utf-8-sig')))
            self._ended[job] = found
            return found
        state = 'running'
        with contextlib.suppress(OSError):
            state = (run / 'state').read_text(encoding='utf-8-sig')
        return {**found, 'state': state, **supervisor.sizes(run, spec)}

    def read(self, job, stream, offset, limit):
        with open(self.folder / job / stream, 'rb') as handle:
            handle.seek(offset)
            return handle.read(limit)


class Link:
    """One connection. What the hub has is learnt anew on each: ``sent`` and ``acked`` start at the hub's own offsets."""

    def __init__(self, ws, jobs, monitor, have):
        self.ws, self.jobs, self.monitor = ws, jobs, monitor
        self.sent = {(job, stream): offset for job, sizes in have.items() for stream, offset in sizes.items()}
        self.acked = dict(self.sent)
        self.told = {}
        self.nudge, self.look = asyncio.Event(), asyncio.Event()

    async def say(self, **frame):
        await self.ws.send(json.dumps(frame))

    async def sample(self):
        found = await asyncio.to_thread(self.monitor.sample)
        states = [self.jobs.status(job)['state'] for job in self.jobs.ids()]
        refusing = self.jobs.refusing()
        return {**found, 'jobs_running': states.count('running'), 'jobs_paused': states.count('paused'),
                'accepting': not refusing, 'refusing': refusing, 'draining': self.jobs.draining}

    async def report(self):
        jobs = [self.jobs.status(job) for job in self.jobs.ids()]
        await self.say(type='report', version=wire.version(), platform=sys.platform, arch=platform.machine(),
                       features=await asyncio.to_thread(metrics.features), metrics=await self.sample(), jobs=jobs)
        self.told = {status['job']: self._news(status) for status in jobs}

    @staticmethod
    def _news(status):
        return status['state'], status['reason']

    async def beat(self):
        last, at = None, 0
        while True:
            now = await self.sample()
            key = ((now['person'] or {}).get('active'), now['refusing'], now['xcode_build'])
            if key != last or time.monotonic() - at >= wire.HEARTBEAT_SECONDS - 0.5:
                await self.say(type='heartbeat', metrics=now)
                last, at = key, time.monotonic()
            with contextlib.suppress(asyncio.TimeoutError):
                await asyncio.wait_for(self.look.wait(), wire.HEARTBEAT_SECONDS / 2)
            self.look.clear()

    async def listen(self):
        orders = {'ack': self._ack, 'start': self._start, 'pause': self._want, 'resume': self._want, 'cancel': self._want,
                  'forget': lambda frame: self.jobs.forget(frame['job']), 'drain': self._drain}
        async for text in self.ws:
            frame = json.loads(text)
            order = orders.get(frame.get('type'))
            if order is not None:  # an unknown order comes from a newer hub
                order(frame)
            self.nudge.set()

    def _ack(self, frame):
        key = (frame['job'], frame['stream'])
        self.acked[key] = max(frame['offset'], self.acked.get(key, 0))
        self.sent.setdefault(key, frame['offset'])

    def _start(self, frame):
        self.jobs.start(frame)
        for stream in wire.STREAMS:
            self.sent.setdefault((frame['job'], stream), 0)
            self.acked.setdefault((frame['job'], stream), 0)

    def _want(self, frame):
        self.jobs.want(frame['job'], 'run' if frame['type'] == 'resume' else frame['type'])

    def _drain(self, frame):
        self.jobs.drain(frame['on'])
        self.look.set()

    async def _pump(self, status):
        """One chunk of each stream, so a loud job does not silence the others. True when there was something to send."""
        busy = False
        for stream in wire.STREAMS:
            key = (status['job'], stream)
            offset = self.sent.get(key)
            if offset is None or offset - self.acked[key] >= wire.WINDOW:
                continue
            data = self.jobs.read(*key, offset, min(wire.CHUNK, status[stream] - offset)) if status[stream] > offset else b''
            if data:
                await self.ws.send(wire.pack_output(*key, offset, data))
                self.sent[key] = offset + len(data)
                busy = True
        return busy

    async def serve(self):
        while True:
            self.nudge.clear()
            busy = active = False
            for job in self.jobs.ids():
                status = self.jobs.status(job)
                busy |= await self._pump(status)
                active |= status['state'] in wire.OPEN_STATES
                if self.told.get(job) != self._news(status):
                    await self.say(type='status', **status)
                    self.told[job] = self._news(status)
            if not busy:
                with contextlib.suppress(asyncio.TimeoutError):
                    await asyncio.wait_for(self.nudge.wait(), LOOK_SECONDS if active else wire.HEARTBEAT_SECONDS)


async def _hear(ws):
    return json.loads(await asyncio.wait_for(ws.recv(), wire.HANDSHAKE_SECONDS))


async def shake(ws, config):
    """Both sides prove the secret; this side goes first in asking, so it never takes an order from a stranger."""
    host, mine = config['host'], wire.nonce()
    await ws.send(json.dumps({'type': 'hello', 'host': host, 'nonce': mine, 'protocol': wire.PROTOCOL, 'features': []}))
    challenge = await _hear(ws)
    terms = (host, mine, challenge['nonce'], challenge['protocol'])
    if not wire.proven(challenge['proof'], wire.proof(config['secret'], 'hub', *terms)):
        raise Refused('the peer does not hold the secret of this machine')
    await ws.send(json.dumps({'type': 'auth', 'proof': wire.proof(config['secret'], 'helper', *terms)}))
    return (await _hear(ws))['jobs']


async def session(config, jobs, monitor, met):
    async with connect(config['hub'], max_size=wire.TO_HELPER_MAX, ping_interval=10, ping_timeout=20, compression=None,
                       open_timeout=10, close_timeout=2, proxy=None) as ws:
        link = Link(ws, jobs, monitor, await shake(ws, config))
        await link.report()
        logger.info('connected')
        met.set()
        tasks = [asyncio.create_task(work()) for work in (link.listen, link.serve, link.beat)]
        try:
            done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
            for task in done:
                task.result()
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)


async def give_way(jobs, monitor):
    """The person comes first at once, whether or not the hub can be reached."""
    while jobs.room.works:
        person = await asyncio.to_thread(monitor.person)
        jobs.hold(bool(person and person['needed']))
        await asyncio.sleep(YIELD_SECONDS)


async def run(home):
    config = json.loads((home / 'helper.json').read_text(encoding='utf-8-sig'))
    jobs = Jobs(home, config['disk_min'], config['max_jobs'], config.get('group', room.NAME))
    monitor = metrics.Monitor()
    jobs.recover()
    yielding = asyncio.create_task(give_way(jobs, monitor))  # noqa: F841 -- a task nobody holds may be collected
    delay = 1
    while True:
        met = asyncio.Event()
        try:
            await session(config, jobs, monitor, met)
        except Refused as exc:
            logger.error('refused: %s', exc)
            delay = REFUSED_SECONDS
        except (OSError, WebSocketException, asyncio.TimeoutError, ValueError, KeyError) as exc:  # noqa: UP041 -- Python 3.9
            code = getattr(getattr(exc, 'rcvd', None), 'code', None)
            logger.warning('not connected: %s', type(exc).__name__ if code is None else f'closed with {code}')
            if code in (wire.CLOSE_REFUSED, wire.CLOSE_VERSION):
                delay = REFUSED_SECONDS
        if met.is_set():
            delay = 1
        jobs.tidy()
        await asyncio.sleep(delay * random.uniform(0.7, 1.3))
        delay = min(delay * 2, 30)


def main():
    logging.basicConfig(level=logging.INFO, format='%(asctime)s %(message)s')
    logging.getLogger('websockets').setLevel(logging.WARNING)
    os.environ.pop('PYTHONPATH', None)  # how this program was found is no business of the jobs
    home = Path(sys.argv[1]).expanduser()
    with open(home / 'helper.lock', 'a', encoding='utf-8') as only:
        fcntl.flock(only, fcntl.LOCK_EX | fcntl.LOCK_NB)
        asyncio.run(run(home))


if __name__ == '__main__':
    main()
