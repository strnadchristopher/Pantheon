"""What each running chat is doing, whether it is alive, and how long is left (``live_progress`` in
``gateway.ready`` ``features``).

Everything is read from what passes through the gateway anyway: the turn's own frames, and figures the running
command itself prints (``terminal_backends.command_progress``). No model is asked and nothing is guessed: a
command that states no figure has no bar. Only a command already silent for minutes has its processes looked at. Callers on a worker thread only note what they
saw in memory. ``tick``, on the attention list's existing once-a-second pass, sends it to the clients as
``session.progress``, at most every ``_BAR_EVERY`` seconds for a chat whose figures move and every
``_ALIVE_EVERY`` for one that is only alive.

A chat that is silent for much longer than normal is ``quiet``. When it stays that way, the main agent is asked
once to look at it, and only then does the row say so (``checking``).
"""
from __future__ import annotations

import asyncio
import hashlib
import json
import logging
import threading
import time
from collections import OrderedDict
from contextlib import suppress
from dataclasses import dataclass, field
from functools import partial

from gateway.session_persistence import authority_persistence
from terminal_backends.command_progress import ProgressReader
from tui_gateway.transport import send_to_all

logger = logging.getLogger(__name__)

HISTORY_KEY = 'live_progress.history.v1'
#: A full bar is shown this long.
_FULL_SECONDS = 5
#: A chat this long without a sign of life is quiet; one that stays so this long is looked at.
QUIET_SECONDS = 4 * 60
CHECK_SECONDS = 10 * 60
COMMAND_MAX = 400
_BAR_EVERY = 2.0
_ALIVE_EVERY = 5.0
#: A command's usual time is stated after this many runs, when the longest took at most ``_SPREAD`` times the shortest.
_RUNS, _SPREAD, _WORTH = 3, 3.0, 20.0
_HISTORY_COMMANDS, _HISTORY_RUNS = 200, 8
#: Tools that wait for something else, which shows its own progress.
_WAITS = frozenset({'process_manage', 'clarify', 'delegate_task'})
#: A silent command's processes are looked at this long after its last sign of life, and then this often.
_LOOK_AFTER, _LOOK_EVERY = 3 * 60, 30


@dataclass
class _Job:
    """One thing being done: in plain words, the command behind it, and the reader of what it prints."""
    words: str
    command: str
    started: float
    reader: ProgressReader | None = None
    pid: int | None = None
    used: tuple | None = None  # its processes' work so far, when last looked at

    @property
    def progress(self):
        return self.reader.latest if self.reader else None

    @property
    def stated_at(self):
        return self.reader.stated_at if self.reader else 0.0


@dataclass
class _Live:
    active: float
    job: _Job | None = None
    call: str = ''
    tool: str = ''
    background: dict = field(default_factory=dict)
    steps: list = field(default_factory=list)
    took: list = field(default_factory=list)
    step_at: float = 0.0
    asked: bool = False  # the main agent was asked about this silence
    checking: bool = False  # and the ask reached it
    quiet: bool = False
    changed: bool = True
    sent: float = 0.0
    sent_active: float = 0.0


class _Board:
    def __init__(self):
        self.lock, self.chats = threading.Lock(), {}
        self.history, self.loaded = OrderedDict(), False
        self.unsaved, self.looked = False, 0.0

    def load(self, authority):
        """Read the earlier runs back, off the turn's own path."""
        try:
            held = json.loads(authority_persistence(authority).state_meta.get(HISTORY_KEY) or '{}')
        except (ValueError, TypeError):
            held = {}
        with self.lock:
            for key, runs in self.history.items():
                held[key] = [*held.get(key, ()), *runs][-_HISTORY_RUNS:]
            self.history = OrderedDict((key, runs) for key, runs in held.items() if isinstance(runs, list))
            self.loaded = True

    def chat(self, sid):
        return self.chats.setdefault(sid, _Live(time.time()))

    def remember(self, command, seconds):
        key = _key(command)
        self.history[key] = [*self.history.pop(key, ()), round(seconds, 1)][-_HISTORY_RUNS:]
        while len(self.history) > _HISTORY_COMMANDS:
            self.history.popitem(last=False)
        self.unsaved = True

    def usual(self, command):
        """``[shortest, longest]`` of this very command's earlier runs, once they agree on something."""
        runs = self.history.get(_key(command), ()) if command else ()
        return [min(runs), max(runs)] if len(runs) >= _RUNS and max(runs) <= _SPREAD * min(runs) else None


def _key(command):
    return hashlib.sha256(' '.join(command.split()).encode()).hexdigest()[:16]


_making = threading.Lock()


def _board(authority):
    held = authority.__dict__.get('_live_progress')
    if held is None:
        with _making:
            held = authority.__dict__.get('_live_progress') or authority.__dict__.setdefault('_live_progress', _Board())
    return held


# --- what was seen --------------------------------------------------------------------------------------

def note(authority, sid, event_type, payload):
    """One frame of *sid*'s running turn. Called for every frame, so a plain one only moves the clock."""
    board, payload = _board(authority), payload if isinstance(payload, dict) else {}
    with board.lock:
        chat = board.chat(sid)
        chat.active = now = time.time()
        if event_type == 'tool.start':
            from gateway.session_latest import action_line
            chat.tool, args = str(payload.get('name') or ''), payload.get('args')
            command = args.get('command') if chat.tool == 'terminal' and isinstance(args, dict) else None
            chat.call = str(payload.get('tool_id') or '')
            chat.job = _Job(action_line(chat.tool, args), command if isinstance(command, str) else '', now)
            chat.changed = True
        elif event_type == 'tool.complete':
            if chat.job and chat.call == str(payload.get('tool_id') or ''):
                command, seconds = chat.job.command, now - chat.job.started
                if command and seconds >= _WORTH and not payload.get('is_error'):
                    board.remember(command, seconds)
                chat.job, chat.tool, chat.changed = None, '', True
            _note_steps(chat, payload, now)


def _note_steps(chat, payload, now):
    """The list of steps the agent keeps for itself, from its own tool's answer."""
    from tools.todo_tool import is_todo_tool_name
    if not is_todo_tool_name(payload.get('name')):
        return
    try:
        todos = json.loads(payload.get('result') or '')['todos']
        steps = [item['status'] for item in todos if not item.get('parent') and item['status'] != 'cancelled']
    except (ValueError, TypeError, KeyError, AttributeError):
        return
    finished = steps.count('completed') - chat.steps.count('completed')
    if finished == 1 and chat.step_at:
        chat.took = [*chat.took, now - chat.step_at][-20:]
    if finished or len(steps) != len(chat.steps):
        chat.step_at = now
    if steps.count('completed') < chat.steps.count('completed'):
        chat.took = []
    chat.steps, chat.changed = steps, True


def command(authority, sid, reader, pid):
    """The command *sid*'s turn waits for started; *reader* follows its output."""
    board = _board(authority)
    with board.lock:
        chat = board.chats.get(sid)
        if chat is None or chat.job is None:
            return
        chat.job.reader, chat.job.pid = reader, pid


def background(authority, sid, process):
    """A background process of *sid* started, or ended."""
    board = _board(authority)
    with board.lock:
        if process.exited:
            chat = board.chats.get(sid)
            if chat and chat.background.pop(process.id, None):
                chat.changed = True
            return
        chat = board.chat(sid)
        from agent.plain_command import plain_command
        chat.background[process.id] = _Job(
            plain_command(process.command), process.command, process.started_at or time.time(), process.progress,
            process.pid if process.pid_scope == 'host' else None)
        chat.changed = True


def settle(authority, sid):
    """*sid*'s turn ended: what it was doing is over, and its background work goes on."""
    board = authority.__dict__.get('_live_progress')
    if board is None:
        return
    with board.lock:
        chat = board.chats.get(sid)
        if chat is None:
            return
        chat.job, chat.tool, chat.changed = None, '', True
        if not chat.background:
            del board.chats[sid]


# --- what is said ---------------------------------------------------------------------------------------

def _shown(command):
    from agent.redact import redact_sensitive_text
    return ' '.join(redact_sensitive_text(command, code_file=True).split())[:COMMAND_MAX] if command else ''


def _bar(progress, at):
    if progress is None:
        return None
    if progress.unit != 'items' and progress.done >= progress.total and time.time() - at > _FULL_SECONDS:
        return None  # that download is in; the command is busy with something it gives no figure for
    return {'unit': progress.unit, 'done': progress.done, 'total': progress.total, 'rate': progress.rate,
            'left': progress.left, 'each': list(progress.each) if progress.each else None, 'at': at}


def _silent_by_design(tool, job):
    """A wait says nothing until it ends."""
    return job.progress is None and (tool in _WAITS or job.words.startswith('Waiting'))


def _speaks(chat):
    """The job that speaks for the chat: what its turn is on, else the background job with the newest figure."""
    if chat.job and not _silent_by_design(chat.tool, chat.job):
        return chat.job
    return max(chat.background.values(), key=lambda job: (job.progress is not None, job.stated_at), default=chat.job)


def _catch_up(chat):
    """Look at what its commands printed since the last look."""
    for job in (chat.job, *chat.background.values()):
        if job and job.reader:
            before = job.progress
            chat.changed = job.reader.look() is not before or chat.changed
            chat.active = max(chat.active, job.reader.printed_at)


def _said(board, chat):
    job = _speaks(chat)
    job = job or _Job('', '', None)
    done = chat.steps.count('completed')
    steps = None
    if len(chat.steps) > 1:
        steps = {'done': done, 'running': int('in_progress' in chat.steps), 'total': len(chat.steps),
                 'each': [min(chat.took), max(chat.took)] if len(chat.took) >= 2 else None}
    return {'action': job.words, 'command': _shown(job.command), 'started_at': job.started, 'active_at': chat.active,
            'bar': _bar(job.progress, job.stated_at), 'steps': steps,
            'usual': board.usual(job.command) if job.progress is None else None,
            'quiet': chat.quiet, 'checking': chat.checking}


def read(authority, sid):
    """*sid*'s progress as a row of the attention list carries it, or ``None`` when nothing was seen yet."""
    board = _board(authority)
    with board.lock:
        chat = board.chats.get(sid)
        if chat is None:
            return None
        _catch_up(chat)
        return _said(board, chat)


# --- the once-a-second pass -----------------------------------------------------------------------------

def _due(board, chat, now):
    since = now - chat.sent
    return chat.changed and since >= _BAR_EVERY or chat.active > chat.sent_active and since >= _ALIVE_EVERY


def _waits_for_person(authority, sid):
    live = authority.sessions.get(sid)
    return bool(getattr(getattr(live, 'controls', None), 'pending', None))


def _look(authority, now):
    """``(frames to send, chats to have looked at)``, all from memory."""
    board, frames, ask = _board(authority), [], []
    with board.lock:
        for sid in [sid for sid, chat in board.chats.items() if sid not in authority.executing and not chat.background]:
            del board.chats[sid]
        for sid, chat in board.chats.items():
            _catch_up(chat)
            job = _speaks(chat)
            waits = _waits_for_person(authority, sid) or bool(job and _silent_by_design(chat.tool if job is chat.job else '', job))
            usual = board.usual(job.command) if job else None
            slack = 2 * usual[1] if usual else 0
            silent = now - chat.active
            quiet = not waits and silent >= max(QUIET_SECONDS, slack)
            if quiet != chat.quiet:
                chat.quiet, chat.changed = quiet, True
                chat.asked, chat.checking = chat.asked and quiet, chat.checking and quiet
            if quiet and not chat.asked and silent >= max(CHECK_SECONDS, 2 * slack):
                ask.append((sid, chat.active, _said(board, chat)))
            if _due(board, chat, now):
                chat.changed, chat.sent, chat.sent_active = False, now, chat.active
                frames.append((sid, _said(board, chat)))
    return frames, ask


_ASK = ('[Progress watch] The thread @session:{sid} ("{title}") has shown no sign of life for {minutes} minutes. It was '
        'last seen here: {action}. Look at whether it is stuck or only slow. If it is stuck, get it moving with home_steer. '
        'This is from Pantheon, not the user: do not address the user or end with a question. Tell the user only if it '
        'needs something no agent can do; otherwise reply [SILENT].')


async def _check(authority, sid, active, said, now):
    """Ask the main agent to look at a quiet chat, once for each silence."""
    from gateway.session_authorities import async_owner_scope
    from gateway.session_cron import _admit_local_delivery
    from persistence.authority.vocabulary import HOME_SESSION_KEY
    store = authority_persistence(authority)
    home = await asyncio.to_thread(store.state_meta.get, HOME_SESSION_KEY)
    if not home or sid in {home, store.lineage.tip(home)}:
        return False
    row = await asyncio.to_thread(store.sessions.get, sid)
    text = _ASK.format(sid=sid, title=(row.title if row else None) or 'Untitled chat', minutes=int((now - active) // 60),
                       action=said['action'] or 'thinking')
    async with async_owner_scope(authority):
        return await _admit_local_delivery(authority, home, text, {}, request_id=f'quiet:{sid}:{int(active)}',
                                           producer='progress')


def _work(pid):
    """What *pid* and its children have used so far: processor time and bytes moved. ``None`` when unknown."""
    try:
        import psutil  # health: allow PLC0415 -- optional on some installs
    except ImportError:
        return None
    from terminal_backends.process_registry_activity import _io_moved
    try:
        root, used = psutil.Process(pid), []
        for process in (root, *root.children(recursive=True)):
            with suppress(psutil.Error):
                cpu = process.cpu_times()
                moved = None
                with suppress(psutil.Error, AttributeError, NotImplementedError):
                    moved = _io_moved(process.io_counters())
                used.append((process.pid, round(cpu.user + cpu.system, 1), moved))
        return tuple(sorted(used))
    except (OSError, psutil.Error):
        return None


async def _look_closer(board, now):
    """A compiler piped into ``tail`` prints nothing and still works: its processes tell it from a stuck one."""
    with board.lock:
        silent = [(chat, job) for chat in board.chats.values() if (job := _speaks(chat)) and job.pid
                  and now - chat.active >= _LOOK_AFTER]
    for chat, job in silent:
        used = await asyncio.to_thread(_work, job.pid)
        with board.lock:
            if used is not None and job.used is not None and used != job.used:
                chat.active = now
            job.used = used


async def tick(authority):
    now, board = time.time(), _board(authority)
    if not board.loaded:
        await asyncio.to_thread(board.load, authority)
    if now - board.looked >= _LOOK_EVERY:
        board.looked = now
        await _look_closer(board, now)
    frames, ask = _look(authority, now)
    clients = list(getattr(authority, 'events', {}).values())
    for sid, said in frames:
        send_to_all(clients, {"jsonrpc": "2.0", "method": "event", "params": {
            "type": "session.progress", "session_id": sid, "payload": {"session_id": sid, "progress": said}}}, logger, wait=False)
    for sid, active, said in ask:
        with board.lock:  # asked once, whatever comes of it: a refusal must not repeat every second
            board.chats[sid].asked = True
        try:
            reached = await _check(authority, sid, active, said, now)
        except Exception:  # health: allow BLE001 -- a check that cannot be sent never stops the feed
            logger.info('Nobody could be asked to look at quiet chat %s', sid, exc_info=True)
            reached = False
        with board.lock:
            if (chat := board.chats.get(sid)) is not None:
                chat.checking, chat.changed = bool(reached), True
    if board.unsaved:
        board.unsaved = False
        from gateway.session_runtime_workers import tracked_write
        with board.lock:
            held = json.dumps(board.history, separators=(',', ':'))
        await tracked_write(authority, partial(authority_persistence(authority).state_meta.set, HISTORY_KEY, held))
