"""The gateway's side of the fleet: takes helper connections and keeps the record of every remote job.

Runs on its own thread and event loop, so neither a stalled gateway loop nor a loud job holds up the other. Records are in
``HERMES_HOME/fleet/fleet.db`` and received output in ``fleet/jobs/<id>/``; the size of an output file is the only record
of how much has arrived. Trust: a peer that has not proven a registered host's secret gets a proof it cannot check, then a
closed connection; the local socket belongs to this user alone."""
from __future__ import annotations

import asyncio
import base64
import contextlib
import ipaddress
import json
import logging
import os
from pathlib import Path
import secrets
import shutil
import time
from typing import Literal

from pydantic import BaseModel, Field, ValidationError
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed

from agent.memory_provider import spawn_context_thread
from gateway.fleet import wire
from gateway.fleet.client import FleetError, socket_path
from hermes_cli.sqlite_util import open_db

logger = logging.getLogger(__name__)
RETRY_SECONDS = 1
WAIT_MAX = 300
KEEP_SECONDS = 7 * 86400
REQUEST_MAX = 8 * 1024 * 1024
_TAILNET = ipaddress.ip_network('100.64.0.0/10')
_SCHEMA = """CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY, host TEXT NOT NULL, label TEXT NOT NULL DEFAULT '', spec TEXT, state TEXT NOT NULL,
    want TEXT NOT NULL DEFAULT 'run', sent INTEGER NOT NULL DEFAULT 0, repeat_safe INTEGER NOT NULL DEFAULT 0,
    reason TEXT, code INTEGER, signal INTEGER, created REAL NOT NULL, started REAL, ended REAL, ending TEXT,
    forgotten INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS jobs_host ON jobs (host, state);
CREATE TABLE IF NOT EXISTS hosts (name TEXT PRIMARY KEY, seen REAL, report TEXT, drain INTEGER)"""


class Hello(BaseModel):
    type: Literal['hello']
    host: str = Field(max_length=64)
    nonce: str = Field(min_length=16, max_length=128)
    protocol: tuple[int, int]


class Auth(BaseModel):
    type: Literal['auth']
    proof: str


class JobStatus(BaseModel):
    job: str = Field(pattern=r'^[a-z0-9-]{8,64}$')
    state: Literal['running', 'paused', 'exited', 'cancelled', 'limit', 'failed', 'rejected', 'lost']
    repeat_safe: bool = False
    label: str = ''
    reason: str | None = None
    code: int | None = None
    signal: int | None = None
    started: float | None = None
    ended: float | None = None
    out: int = Field(ge=0)
    err: int = Field(ge=0)


class Metrics(BaseModel, extra='allow'):
    accepting: bool
    refusing: list[str]
    draining: bool


class Heartbeat(BaseModel):
    metrics: Metrics


class Report(BaseModel):
    type: Literal['report']
    version: str
    platform: str
    arch: str
    features: list[str]
    metrics: Metrics
    jobs: list[JobStatus]


class Output(BaseModel):
    job: str
    stream: Literal['out', 'err']
    offset: int = Field(ge=0)


class Start(BaseModel, extra='forbid'):
    host: str
    argv: list[str] = Field(min_length=1)
    job: str = Field(pattern=r'^[a-z0-9-]{8,64}$')
    cwd: str | None = Field(None, pattern=r'^(/|~/|~$)')
    env: dict[str, str] = {}
    stdin: str = Field('', max_length=wire.STDIN_MAX * 4 // 3 + 4)
    merge: bool = False
    repeat_safe: bool = False
    timeout: float | None = Field(None, gt=0)
    max_output: int = Field(64 * 1024 * 1024, gt=0)
    nice: int = Field(10, ge=0, le=19)
    label: str = Field('', max_length=200)
    yields: bool = True  # stands still while a game or a call needs the machine


class Gap(Exception):
    """Output arrived that does not join what is here: the connection starts over from the true offset."""


def allowed_address(text):
    address = ipaddress.ip_address(text)
    return address.is_loopback or address in _TAILNET


class Hub:
    def __init__(self, home):
        self.folder = Path(home) / 'fleet'
        self.links = {}    # host -> live connection
        self.metrics = {}  # host -> last heartbeat, this connection
        self._changed = asyncio.Event()
        self.db = open_db(self.folder / 'fleet.db', db_label='fleet', synchronous_full=True, check_same_thread=False,
                          initialize=lambda db: db.executescript(_SCHEMA))

    # Records

    def config(self):
        return json.loads((self.folder / 'hosts.json').read_text(encoding='utf-8-sig'))

    def row(self, job):
        row = self.db.execute('SELECT * FROM jobs WHERE id = ? AND NOT forgotten', (job,)).fetchone()
        if row is None:
            raise FleetError('unknown_job')
        return row

    def change(self, job, **values):
        with self.db:
            self.db.execute(f"UPDATE jobs SET {', '.join(f'{key} = ?' for key in values)} WHERE id = ?",
                            (*values.values(), job))
        self.wake()

    def wake(self):
        self._changed.set()
        self._changed = asyncio.Event()

    def size(self, job, stream):
        try:
            return (self.folder / 'jobs' / job / stream).stat().st_size
        except FileNotFoundError:
            return 0

    def append(self, head, data):
        """Joins a chunk to what is here: what came before is skipped, and a hole is refused."""
        have = self.size(head.job, head.stream)
        if head.offset > have:
            raise Gap
        with open(self.folder / 'jobs' / head.job / head.stream, 'ab') as handle:
            handle.write(data[have - head.offset:])

    def sync(self, job):
        for stream in wire.STREAMS:
            with contextlib.suppress(FileNotFoundError), open(self.folder / 'jobs' / job / stream, 'rb') as handle:
                os.fsync(handle.fileno())

    def piece(self, job, stream, offset, limit):
        try:
            with open(self.folder / 'jobs' / job / stream, 'rb') as handle:
                handle.seek(offset)
                return handle.read(limit)
        except FileNotFoundError:
            return b''

    def quiet(self, row):
        """Seconds since its last output, or since it started."""
        heard = row['started'] or row['created']
        with contextlib.suppress(FileNotFoundError):
            heard = max(heard, (self.folder / 'jobs' / row['id'] / 'out').stat().st_mtime)
        return max(0, time.time() - heard)

    def view(self, row):
        final = row['state'] in wire.FINAL_STATES
        return {**{key: row[key] for key in ('id', 'host', 'label', 'state', 'reason', 'code', 'signal', 'created', 'started',
                                            'ended')},
                'final': final, 'complete': final and row['state'] != 'abandoned', 'repeat_safe': bool(row['repeat_safe']),
                'out': self.size(row['id'], 'out'), 'err': self.size(row['id'], 'err'),
                'quiet': self.quiet(row), 'host_connected': row['host'] in self.links}

    def tidy(self):
        """Output is kept for as long as a machine keeps its own."""
        ended = self.db.execute('SELECT id FROM jobs WHERE NOT forgotten AND ended < ?', (time.time() - KEEP_SECONDS,)).fetchall()
        for row in ended:
            self.drop(row['id'])

    def drop(self, job):
        self.change(job, forgotten=1, spec=None)  # the id stays: a machine that was away may still report it
        shutil.rmtree(self.folder / 'jobs' / job, ignore_errors=True)

    # Helpers

    async def tell(self, host, **frame):
        """Lost with the connection if it drops: every order is also in the records, and the next report settles it."""
        link = self.links.get(host)
        if link is not None:
            with contextlib.suppress(ConnectionClosed):
                await link.send(json.dumps(frame))

    async def shake(self, ws):
        hello = Hello.model_validate_json(await asyncio.wait_for(ws.recv(), wire.HANDSHAKE_SECONDS))
        protocol = wire.agree(hello.protocol)
        if protocol is None:
            await ws.close(wire.CLOSE_VERSION)
            return None
        known = self.config()['hosts'].get(hello.host)
        secret = known['secret'] if known else secrets.token_hex(32)
        mine = wire.nonce()
        terms = (hello.host, hello.nonce, mine, protocol)
        await ws.send(json.dumps({'type': 'challenge', 'nonce': mine, 'protocol': protocol,
                                  'proof': wire.proof(secret, 'hub', *terms)}))
        auth = Auth.model_validate_json(await asyncio.wait_for(ws.recv(), wire.HANDSHAKE_SECONDS))
        if not known or not wire.proven(auth.proof, wire.proof(secret, 'helper', *terms)):
            logger.warning('Fleet hub refused a peer')
            await ws.close(wire.CLOSE_REFUSED)
            return None
        return hello.host

    async def connection(self, ws):
        try:
            host = await self.shake(ws)
        except (ValidationError, TimeoutError, ConnectionClosed, UnicodeDecodeError):
            await ws.close(wire.CLOSE_REFUSED)
            return
        if host is None:
            return
        old = self.links.pop(host, None)
        if old is not None:
            await old.close(wire.CLOSE_REPLACED)
        try:
            open_jobs = self.db.execute("SELECT id FROM jobs WHERE host = ? AND state IN ('pending', 'running', 'paused')", (host,))
            await ws.send(json.dumps({'type': 'welcome', 'jobs': {
                row['id']: {stream: self.size(row['id'], stream) for stream in wire.STREAMS} for row in open_jobs}}))
            report = Report.model_validate_json(await asyncio.wait_for(ws.recv(), wire.SILENT_SECONDS))
            self.links[host] = ws
            await self.settle(host, report)
            logger.info('Fleet host %s connected with %d jobs', host, len(report.jobs))
            while True:
                await self.receive(host, ws, await asyncio.wait_for(ws.recv(), wire.SILENT_SECONDS))
        except Gap:
            await ws.close(wire.CLOSE_GAP)
        except (ValidationError, ValueError):
            logger.warning('Fleet host %s sent something unreadable', host, exc_info=True)
            await ws.close(1008)
        except (ConnectionClosed, TimeoutError):
            await ws.close()
        finally:
            if self.links.get(host) is ws:
                del self.links[host]
                with self.db:
                    self.db.execute('UPDATE hosts SET seen = ? WHERE name = ?', (time.time(), host))
                self.wake()

    async def settle(self, host, report):
        """Both sides say what they hold, and every difference has one answer."""
        self.metrics[host] = report.metrics.model_dump()
        self.tidy()
        with self.db:
            self.db.execute('INSERT INTO hosts (name, seen, report) VALUES (?, ?, ?) '
                            'ON CONFLICT (name) DO UPDATE SET seen = excluded.seen, report = excluded.report',
                            (host, time.time(), report.model_dump_json(exclude={'jobs', 'metrics'})))
        drain = self.db.execute('SELECT drain FROM hosts WHERE name = ?', (host,)).fetchone()['drain']
        if drain is not None and bool(drain) != report.metrics.draining:
            await self.tell(host, type='drain', on=bool(drain))
        held = {status.job for status in report.jobs}
        for status in report.jobs:
            await self.status(host, status)
        for row in self.db.execute("SELECT * FROM jobs WHERE host = ? AND state IN ('pending', 'running', 'paused')",
                                   (host,)).fetchall():
            if row['id'] in held:
                if row['want'] != 'run' or row['state'] == 'paused':
                    await self.tell(host, type='resume' if row['want'] == 'run' else row['want'], job=row['id'])
            elif row['state'] != 'pending':  # it had the job and has no trace of it: a wiped machine
                self.change(row['id'], state='lost', reason='vanished', ended=time.time())
            elif row['want'] == 'cancel':
                self.change(row['id'], state='cancelled', ended=time.time())
            else:
                await self.send_start(row)

    async def send_start(self, row):
        if row['host'] in self.links:
            stdin = (self.folder / 'jobs' / row['id'] / 'stdin').read_bytes()
            self.change(row['id'], sent=1)
            await self.tell(row['host'], type='start', **json.loads(row['spec']), stdin=base64.b64encode(stdin).decode())
            if row['want'] == 'pause':
                await self.tell(row['host'], type='pause', job=row['id'])

    async def receive(self, host, ws, frame):
        if isinstance(frame, bytes):
            header, data = wire.unpack_output(frame)
            await self.output(host, ws, Output.model_validate(header), data)
            return
        kind = json.loads(frame).get('type')
        if kind == 'heartbeat':
            self.metrics[host] = Heartbeat.model_validate_json(frame).metrics.model_dump()
        elif kind == 'status':
            await self.status(host, JobStatus.model_validate_json(frame))

    async def output(self, host, ws, head, data):
        row = self.db.execute('SELECT * FROM jobs WHERE id = ? AND host = ?', (head.job, host)).fetchone()
        if row is None or row['state'] in wire.FINAL_STATES:
            return
        self.append(head, data)
        await ws.send(json.dumps({'type': 'ack', 'job': head.job, 'stream': head.stream,
                                  'offset': self.size(head.job, head.stream)}))
        self.wake()
        await self.finish(row)

    async def status(self, host, status):
        job = status.job
        row = self.db.execute('SELECT * FROM jobs WHERE id = ?', (job,)).fetchone()
        if row is None:  # this gateway lost its record, or never had it: the machine is right about what it runs
            (self.folder / 'jobs' / job).mkdir(parents=True, exist_ok=True)
            with self.db:
                self.db.execute('INSERT INTO jobs (id, host, label, state, sent, repeat_safe, created) VALUES (?, ?, ?, ?, 1, ?, ?)',
                                (job, host, status.label, 'running', status.repeat_safe, status.started or time.time()))
            for stream in wire.STREAMS:
                await self.tell(host, type='ack', job=job, stream=stream, offset=0)
        elif row['host'] != host:
            logger.warning('Fleet host %s reported a job of another host', host)
            return
        elif row['state'] in wire.FINAL_STATES:
            await self.tell(host, type='forget' if status.state in wire.FINAL_STATES else 'cancel', job=job)
            return
        if status.state in wire.FINAL_STATES:
            self.change(job, ending=status.model_dump_json(), started=status.started)
            await self.finish(self.db.execute('SELECT * FROM jobs WHERE id = ?', (job,)).fetchone())
        else:
            self.change(job, state=status.state, started=status.started)

    async def finish(self, row):
        """A job is over here once its machine said so and every byte it wrote has arrived."""
        row = self.db.execute('SELECT * FROM jobs WHERE id = ?', (row['id'],)).fetchone()
        if row['ending'] is None or row['state'] in wire.FINAL_STATES:
            return
        end = JobStatus.model_validate_json(row['ending'])
        if any(self.size(end.job, stream) < getattr(end, stream) for stream in wire.STREAMS):
            return
        self.sync(end.job)
        self.change(end.job, state=end.state, reason=end.reason, code=end.code, signal=end.signal, ended=end.ended)
        with contextlib.suppress(FileNotFoundError):
            (self.folder / 'jobs' / end.job / 'stdin').unlink()
        await self.tell(row['host'], type='forget', job=end.job)

    # Requests of the local client

    def host(self, name):
        if name not in self.config()['hosts']:
            raise FleetError('unknown_host')
        row = self.db.execute('SELECT * FROM hosts WHERE name = ?', (name,)).fetchone()
        report = json.loads(row['report']) if row and row['report'] else {}
        now = self.metrics.get(name)
        up = name in self.links
        return {'name': name, 'connected': up, 'last_seen': time.time() if up else row and row['seen'],
                'accepting': bool(up and now['accepting']), 'refusing': now['refusing'] if now else [],
                'draining': now['draining'] if now else bool(row and row['drain']),
                'helper_version': report.get('version'), 'protocol': wire.PROTOCOL[1] if up else None,
                'outdated': bool(report) and report['version'] != wire.version(), 'platform': report.get('platform'),
                'arch': report.get('arch'), 'features': report.get('features', []), 'metrics': now}

    async def do_hosts(self):
        return [self.host(name) for name in self.config()['hosts']]

    async def do_start(self, **given):
        start = Start.model_validate(given)
        if start.host not in self.config()['hosts']:
            raise FleetError('unknown_host')
        row = self.db.execute('SELECT * FROM jobs WHERE id = ?', (start.job,)).fetchone()
        if row is None:
            folder = self.folder / 'jobs' / start.job
            folder.mkdir(parents=True, exist_ok=True, mode=0o700)
            (folder / 'stdin').write_bytes(base64.b64decode(start.stdin, validate=True))
            with self.db:
                self.db.execute('INSERT INTO jobs (id, host, label, spec, state, repeat_safe, created) VALUES (?, ?, ?, ?, ?, ?, ?)',
                                (start.job, start.host, start.label, start.model_dump_json(exclude={'host', 'stdin'}), 'pending',
                                 start.repeat_safe, time.time()))
            await self.send_start(self.row(start.job))
        return self.view(self.row(start.job))

    async def do_job(self, job):
        return self.view(self.row(job))

    async def do_jobs(self, host=None, open_only=False):
        rows = self.db.execute('SELECT * FROM jobs WHERE NOT forgotten AND (? IS NULL OR host = ?) ORDER BY created', (host, host))
        return [self.view(row) for row in rows if not open_only or row['state'] in wire.OPEN_STATES]

    async def do_wait(self, job, timeout, after=None):
        until = time.monotonic() + min(timeout, WAIT_MAX)
        first = self.row(job)['state']
        while True:
            changed = self._changed  # taken before looking, so a change in between is not missed
            now = self.view(self.row(job))
            left = until - time.monotonic()
            news = after is not None and (now['state'] != first or any(now[stream] > after.get(stream, 0) for stream in wire.STREAMS))
            if now['final'] or news or left <= 0:
                return now
            with contextlib.suppress(TimeoutError):
                await asyncio.wait_for(changed.wait(), left)

    async def do_read(self, job, stream, offset, limit):
        self.row(job)
        if stream not in wire.STREAMS or offset < 0:
            raise FleetError('bad_request')
        return base64.b64encode(self.piece(job, stream, offset, min(limit, 4 * 1024 * 1024))).decode()

    async def do_want(self, job, what):
        row = self.row(job)
        if row['state'] in wire.FINAL_STATES or row['want'] == 'cancel':
            return self.view(row)
        self.change(job, want=what)
        if what == 'cancel' and not row['sent']:
            self.change(job, state='cancelled', ended=time.time())
        else:
            await self.tell(row['host'], type='resume' if what == 'run' else what, job=job)
        return self.view(self.row(job))

    async def do_abandon(self, job):
        row = self.row(job)
        if row['state'] not in wire.FINAL_STATES:
            self.change(job, state='abandoned', ended=time.time())
            await self.tell(row['host'], type='cancel', job=job)
        return self.view(self.row(job))

    async def do_drain(self, host, on):
        self.host(host)
        with self.db:
            self.db.execute('INSERT INTO hosts (name, drain) VALUES (?, ?) ON CONFLICT (name) DO UPDATE SET drain = excluded.drain',
                            (host, bool(on)))
        await self.tell(host, type='drain', on=bool(on))
        return self.host(host)

    async def do_forget(self, job):
        if self.row(job)['state'] not in wire.FINAL_STATES:
            raise FleetError('not_final')
        self.drop(job)

    async def request(self, reader, writer):
        """One line in, one line out."""
        try:
            asked = json.loads(await reader.readline())
            act = getattr(self, f"do_{asked.pop('do')}", None)
            answer = {'error': 'bad_request'} if act is None else {'ok': await act(**asked)}
        except FleetError as exc:
            answer = {'error': exc.reason}
        except (ValueError, TypeError, KeyError):  # ValidationError is a ValueError
            answer = {'error': 'bad_request'}
        with contextlib.suppress(ConnectionError):
            writer.write(json.dumps(answer).encode() + b'\n')
            await writer.drain()
        writer.close()


async def _bind(open_it, stop):
    """The gateway before this one may still hold the address while it drains."""
    told = False
    while not stop.is_set():
        try:
            return await open_it()
        except OSError as exc:
            if not told:
                logger.warning('Fleet hub waits for its address: %s', exc.strerror)
                told = True
            with contextlib.suppress(TimeoutError):
                await asyncio.wait_for(stop.wait(), RETRY_SECONDS)
    return None


async def serve_hub(home, stop):
    config = json.loads((Path(home) / 'fleet' / 'hosts.json').read_text(encoding='utf-8-sig'))
    if not allowed_address(config['bind']):
        logger.error('Fleet hub not started: it only listens on loopback or a tailnet address')
        return
    waiting = []

    async def handler(ws):
        await ready.wait()
        await waiting[0].connection(ws)

    ready = asyncio.Event()
    # The address is the lock: only its holder opens the records and replaces the local socket.
    server = await _bind(lambda: serve(handler, config['bind'], config.get('port', wire.PORT), max_size=wire.TO_HUB_MAX,
                                       compression=None, ping_interval=10, ping_timeout=20, close_timeout=2,
                                       process_request=_only_our_path), stop)
    if server is None:
        return
    hub = Hub(home)
    waiting.append(hub)
    path = socket_path(home)
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    path.unlink(missing_ok=True)
    before = os.umask(0o177)
    try:
        local = await asyncio.start_unix_server(hub.request, str(path), limit=REQUEST_MAX)
    finally:
        os.umask(before)
    ready.set()
    logger.info('Fleet hub is up')
    try:
        await stop.wait()
    finally:
        local.close()
        server.close()
        await server.wait_closed()
        hub.db.close()


def _only_our_path(connection, request):
    if request.path != wire.PATH:
        return connection.respond(404, '')
    return None


class HubThread:
    def __init__(self, home):
        self._home, self._loop, self._stop = home, asyncio.new_event_loop(), None
        self._thread = spawn_context_thread(target=self._run, name='fleet-hub', daemon=True)
        self._thread.start()

    def _run(self):
        asyncio.set_event_loop(self._loop)
        self._stop = asyncio.Event()
        try:
            self._loop.run_until_complete(serve_hub(self._home, self._stop))
        except Exception:  # health: allow BLE001 -- remote work is off, the gateway goes on
            logger.exception('Fleet hub stopped')
        finally:
            self._loop.close()

    def stop(self, timeout=5):
        with contextlib.suppress(RuntimeError):  # already closed
            self._loop.call_soon_threadsafe(lambda: self._stop.set())
        self._thread.join(timeout)


def start(home):
    """None for a profile without registered machines, which is every profile until ``install`` adds one."""
    return HubThread(home) if (Path(home) / 'fleet' / 'hosts.json').is_file() else None
