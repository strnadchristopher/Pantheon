"""Backend update status: the one record of a release switch, and everything that reads or serves it.

The contract is ``docs/backend-update-status.md``. The updaters (``fork_runtime_update`` and the
``scripts/fork-runtime`` switch scripts) write ``update-status.json`` in the release store. The gateway,
the dashboard and ``hermes-update-status.service`` answer ``GET /api/backend-update`` from it.

Standard library only, and runnable as a plain file: the service and the scripts run an installed copy
outside every release, so a release that cannot start can still be reported on.

    backend_update_status.py [--root DIR] COMMAND, where DIR is the release store

    backend_update_status.py begin  --pid PID --target ID [--previous ID]
    backend_update_status.py step   --pid PID STEP [--detail TEXT] [--limit SECONDS] [--code CODE]
    backend_update_status.py finish --pid PID succeeded|failed [--code CODE]
    backend_update_status.py show
    backend_update_status.py serve  [--host 127.0.0.1] [--port 9121]
"""
from __future__ import annotations

import argparse
import contextlib
import json
import os
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

SCHEMA = 1
ROUTE = "/api/backend-update"
FILE = "update-status.json"
HOLD_S = 30
# How long a finished result stays visible before the status is idle again.
RESULT_TTL_S = 600
ACTIVE = frozenset({"running", "restoring"})

# id -> (label, seconds the step may take before it reads as stalled). Order is the step order.
STEPS = {
    "waiting": ("Waiting for chats to finish", 3900),
    "checking": ("Checking the new version", 300),
    "stopping": ("Stopping the backend", 240),
    "starting": ("Starting the new version", 240),
    "verifying": ("Making sure it works", 180),
}
RESTORING = ("Restoring the previous version", 900)
ORDER = tuple(STEPS)

# Clients show these as they are, so they never carry exception text, paths or titles.
MESSAGES = {
    "protected": "A release, migration or install was still running, so nothing was changed.",
    "busy_timeout": "Chats were still running, so nothing was changed.",
    "incompatible": "The new version can't run the current settings, so nothing was changed.",
    "unhealthy": "The new version didn't start properly. The previous version is back.",
    "restore_failed": "The new version didn't start properly, and neither did the previous one.",
    "updater_died": "The update stopped before it finished.",
    "step_timeout": "This step is taking longer than it should.",
    "failed": "The update couldn't be completed.",
}
_PUBLIC = ("run_id", "detail", "target", "previous", "started_at", "step_started_at", "updated_at", "finished_at",
           "forced", "threads_stopped", "threads_continued")


def default_root():
    data = os.environ.get("XDG_DATA_HOME")
    return (Path(data) if data else Path.home() / ".local/share") / "hermes-fork-runtime"


def _process_start(pid):
    """Kernel start time of ``pid``, or None when it is gone. Tells a reused pid from the updater."""
    try:
        # The command name may hold spaces and parentheses; the fields after it are fixed.
        fields = Path(f"/proc/{int(pid)}/stat").read_text(encoding="utf-8", errors="replace").rpartition(")")[2].split()
    except (OSError, TypeError, ValueError):
        return None
    return None if fields[0] in "ZX" else fields[19]


def _alive(record):
    start = _process_start(record.get("pid"))
    return start is not None and start == record.get("pid_start")


def _read(root):
    try:
        record = json.loads((Path(root) / FILE).read_text(encoding="utf-8-sig"))
    except (OSError, ValueError):
        return None
    return record if isinstance(record, dict) else None


def _write(root, record):
    root = Path(root)
    fd, tmp = tempfile.mkstemp(dir=root, prefix=FILE)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as output:
            json.dump(record, output)
        os.replace(tmp, root / FILE)
    except BaseException:
        with contextlib.suppress(OSError):
            os.unlink(tmp)
        raise


def _error(code):
    return {"code": code, "message": MESSAGES.get(code, MESSAGES["failed"])}


def payload(root, now=None):
    """What every client sees. Never raises: an unreadable record is no evidence of an update."""
    now = time.time() if now is None else now
    record = _read(root)
    try:
        return _payload(record, now) if record else _idle(now)
    except (KeyError, TypeError, ValueError):
        return _idle(now)


def _idle(now):
    return {"schema": SCHEMA, "state": "idle", "now": now}


def _payload(record, now):
    state, step, code = record["state"], record["step"], record.get("code")
    finished_at = record.get("finished_at")
    if state in ACTIVE:
        if not _alive(record):
            # Nobody is left to write the ending. Date it from the last write so it also expires.
            state, code, finished_at = "failed", "updater_died", record["updated_at"]
        elif now - record["step_started_at"] > record["limit_s"]:
            state, code = "stalled", "step_timeout"
    elif state not in ("succeeded", "failed"):
        return _idle(now)
    if finished_at is not None and now - finished_at > RESULT_TTL_S:
        return _idle(now)
    label = RESTORING[0] if step == "restoring" else STEPS[step][0]
    return {
        "schema": SCHEMA, "state": state, **{key: record.get(key) for key in _PUBLIC},
        "step": step, "step_label": label,
        "step_index": None if step == "restoring" else ORDER.index(step) + 1, "step_total": len(ORDER),
        "progress": 1.0 if state == "succeeded" else record["progress"],
        "finished_at": finished_at, "error": _error(code) if code else None, "hold_s": HOLD_S, "now": now,
    }


class Run:
    """One updater process's writes. Reporting is best effort: it must never break an update."""

    def __init__(self, root, pid=None):
        self.root, self.pid = Path(root), pid or os.getpid()

    def _owned(self):
        record = _read(self.root)
        if record and record.get("state") in ACTIVE and record.get("pid") == self.pid and _alive(record):
            return record
        return None

    def _save(self, record):
        with contextlib.suppress(OSError, ValueError, TypeError):
            _write(self.root, {**record, "updated_at": time.time()})

    def begin(self, target, previous=None, forced=False):
        """Start a run. A live run for the same target (an idle wait handing over) is continued."""
        now, current = time.time(), _read(self.root) or {}
        owner = {"pid": self.pid, "pid_start": _process_start(self.pid)}
        if current.get("state") in ACTIVE and current.get("target") == target and _alive(current):
            self._save({**current, **owner})
            return self
        self._save({
            "run_id": str(time.time_ns()), "state": "running", "target": target, "previous": previous,
            "step": ORDER[0], "limit_s": STEPS[ORDER[0]][1], "progress": 0.0, "detail": None, "code": None,
            "started_at": now, "step_started_at": now, "finished_at": None, "forced": forced, **owner,
        })
        return self

    def step(self, step, detail=None, limit=None, code=None):
        """Enter ``step``, or refresh its detail. ``restoring`` carries the ``code`` of what went wrong."""
        record = self._owned()
        if record is None:
            return
        now = time.time()
        if step == "restoring":
            record.update(state="restoring", code=code or "unhealthy")
        elif record["state"] == "restoring" or ORDER.index(step) < ORDER.index(record["step"]):
            return  # steps never go backwards
        else:
            record["progress"] = ORDER.index(step) / len(ORDER)
        if step != record["step"]:
            record.update(step=step, step_started_at=now)
            record["limit_s"] = RESTORING[1] if step == "restoring" else STEPS[step][1]
        if limit is not None:
            record["limit_s"] = limit
        record["detail"] = detail
        self._save(record)

    def note(self, **counts):
        """Add public numbers (``threads_stopped``, ``threads_continued``) to the run."""
        record = self._owned()
        if record is not None:
            self._save({**record, **counts})

    def finish(self, state, code=None):
        record = self._owned()
        if record is None:
            return
        record.update(state=state, detail=None, finished_at=time.time(),
                      code=None if state == "succeeded" else code or "failed")
        self._save(record)


class _Server(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, address, root):
        super().__init__(address, _Handler)
        self.root = root


class _Handler(BaseHTTPRequestHandler):
    server: _Server
    timeout = 5

    def do_GET(self):
        found = self.path.partition("?")[0] == ROUTE
        body = json.dumps(payload(self.server.root) if found else {"detail": "Not Found"}).encode()
        self.send_response(200 if found else 404)
        self.send_header("Content-Type", "application/json")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format, *args):
        """Clients poll every second; an access log would only be noise."""


def serve(root, host, port):
    server = _Server((host, port), root)
    print(f"Backend update status on http://{host}:{server.server_port}{ROUTE}", flush=True)
    server.serve_forever()


def main(argv=None):
    parser = argparse.ArgumentParser(description="Backend update status")
    parser.add_argument("--root", type=Path, default=default_root(), help="release store")
    commands = parser.add_subparsers(dest="command", required=True)
    begin, step, finish = (commands.add_parser(name) for name in ("begin", "step", "finish"))
    for command in (begin, step, finish):
        command.add_argument("--pid", type=int, required=True)
    begin.add_argument("--target", required=True)
    begin.add_argument("--previous")
    step.add_argument("step", choices=(*ORDER, "restoring"))
    step.add_argument("--detail")
    step.add_argument("--limit", type=float)
    finish.add_argument("state", choices=("succeeded", "failed"))
    for command in (step, finish):
        command.add_argument("--code", choices=tuple(MESSAGES))
    commands.add_parser("show")
    server = commands.add_parser("serve")
    server.add_argument("--host", default="127.0.0.1")
    server.add_argument("--port", type=int, default=9121)
    args = parser.parse_args(argv)
    run = Run(args.root, getattr(args, "pid", None))
    {
        "show": lambda: print(json.dumps(payload(args.root), indent=2)),
        "serve": lambda: serve(args.root, args.host, args.port),
        "begin": lambda: run.begin(args.target, args.previous or None),
        "step": lambda: run.step(args.step, args.detail, args.limit, args.code),
        "finish": lambda: run.finish(args.state, args.code),
    }[args.command]()


if __name__ == "__main__":
    sys.exit(main())
