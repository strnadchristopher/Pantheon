"""Drive a Wayland desktop on another machine: :mod:`wayland_backend` runs there, over one persistent SSH connection.

Nothing is installed on that machine. The helper's sources travel over the connection's stdin and run in memory with
its ``python3``; requests and replies are one JSON object per line. The helper lives exactly as long as the connection:
when stdin closes it releases held input, removes its stop shortcut and exits.
"""

from __future__ import annotations

import dataclasses
import inspect
import json
import queue
import re
import signal
import subprocess
import sys
import threading
from typing import IO, Any, Optional

from tools.computer_use.backend import ActionResult, CaptureResult, ComputerUseBackend
from tools.computer_use.wayland_backend import WaylandBackend

_START_TIMEOUT = 20.0
_CALL_TIMEOUT = 30.0
# In import order. Module-level imports in these files may only name the standard library and the ones above them.
_MODULES = ("agent.provider_base", "tools.computer_use.backend", "tools.computer_use.wayland_input",
            "tools.computer_use.wayland_backend", "tools.computer_use.wayland_remote")
_HOST = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_.@-]*")
# No single quote in here: ssh hands it to the remote login shell (sh, fish, ...) inside one pair of them.
_BOOTSTRAP = """
import json, sys, types
job = json.loads(sys.stdin.readline())
for name in ("agent", "tools", "tools.computer_use"):
    sys.modules[name] = types.ModuleType(name)
    sys.modules[name].__path__ = []
for name, source in job["modules"]:
    module = sys.modules[name] = types.ModuleType(name)
    module.__file__ = "/" + name.replace(".", "/") + ".py"
    exec(compile(source, module.__file__, "exec"), module.__dict__)
sys.modules["tools.computer_use.wayland_remote"].serve(sys.stdin, sys.stdout, **job["options"])
"""


# ── on the desktop's machine ────────────────────────────────────────────────
def serve(requests: IO[str], replies: IO[str], **options: Any) -> None:
    """Answer one JSON request per line until the connection closes."""
    def _terminate(*_args: Any) -> None:
        raise SystemExit(0)  # unwinds through the finally below, so nothing stays held

    for sig in (signal.SIGTERM, signal.SIGHUP):  # windows-footgun: ok — runs on the Wayland desktop
        signal.signal(sig, _terminate)
    backend = WaylandBackend(**options)

    def answer(**reply: Any) -> None:
        replies.write(json.dumps(reply) + "\n")
        replies.flush()

    try:
        try:
            backend.start()
        except Exception as exc:  # health: allow BLE001 -- sent to the agent, which raises it
            answer(error=str(exc))
            return
        answer(result="ready")
        for line in requests:
            request = json.loads(line)
            try:
                result = getattr(backend, request["method"])(*request["args"], **request["kwargs"])
                kind = type(result).__name__ if dataclasses.is_dataclass(result) else None
                answer(result=dataclasses.asdict(result) if kind else result, kind=kind,
                       app=backend._last_app, target=backend._last_target)
            except Exception as exc:  # health: allow BLE001 -- sent to the agent, which raises it
                answer(error=str(exc))
    finally:
        backend.stop()


# ── on the agent's machine ──────────────────────────────────────────────────
class RemoteWaylandBackend(ComputerUseBackend):
    def __init__(self, host: str, **options: Any) -> None:
        if not _HOST.fullmatch(host):
            raise ValueError(f"computer_use.wayland.host {host!r} is not an SSH host name")
        self._host, self._options = host, options
        self._process: Optional[subprocess.Popen[str]] = None
        self._replies: queue.Queue[Optional[str]] = queue.Queue()
        self._last_app: Optional[str] = None
        self._last_target: Optional[dict[str, Any]] = None

    def _command(self) -> list[str]:
        return ["ssh", "-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "-o", "ServerAliveInterval=5",
                "-o", "ServerAliveCountMax=2", "--", self._host, f"exec python3 -u -c '{_BOOTSTRAP}'"]

    # ── lifecycle ───────────────────────────────────────────────────────────
    def start(self) -> None:
        from terminal_backends.local import served_profile_child_env  # health: allow PLC0415 -- absent on the desktop side

        modules = [(name, inspect.getsource(sys.modules[name])) for name in _MODULES]
        process = subprocess.Popen(self._command(), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=subprocess.DEVNULL, env=served_profile_child_env(), text=True, encoding="utf-8")
        replies: queue.Queue[Optional[str]] = queue.Queue()

        def pump() -> None:
            assert process.stdout is not None
            for line in process.stdout:
                replies.put(line)
            replies.put(None)

        self._process, self._replies = process, replies
        threading.Thread(target=pump, name="wayland-remote", daemon=True).start()
        self._exchange({"modules": modules, "options": self._options}, _START_TIMEOUT)

    def stop(self) -> None:
        process, self._process = self._process, None
        if process is None:
            return
        try:
            if process.stdin is not None:
                process.stdin.close()  # the helper cleans up and exits on end of input
            process.wait(timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            process.kill()
            process.wait()

    def is_available(self) -> bool:
        return True

    def _exchange(self, message: dict[str, Any], timeout: float) -> dict[str, Any]:
        """One request, one reply. After a timeout or a lost connection the outcome is unknown, so the connection is
        dropped and the request is never replayed."""
        if self._process is None or self._process.stdin is None:
            raise RuntimeError(f"not connected to {self._host}")
        try:
            self._process.stdin.write(json.dumps(message) + "\n")
            self._process.stdin.flush()
            line = self._replies.get(timeout=timeout)
        except (OSError, queue.Empty):
            line = None
        if line is None:
            self.stop()
            raise ConnectionError(f"lost the connection to {self._host}; the last action may or may not have happened")
        reply = json.loads(line)
        if "error" in reply:
            raise RuntimeError(reply["error"])
        return reply

    def _call(self, method: str, *args: Any, **kwargs: Any) -> Any:
        if self._process is None:
            self.start()  # a fresh connection: the helper has no capture yet, so stale coordinates are refused
        reply = self._exchange({"method": method, "args": args, "kwargs": kwargs}, _CALL_TIMEOUT)
        self._last_app, self._last_target = reply["app"], reply["target"]
        kind = {"ActionResult": ActionResult, "CaptureResult": CaptureResult}.get(reply["kind"] or "")
        return kind(**reply["result"]) if kind else reply["result"]

    # ── the backend contract, forwarded ─────────────────────────────────────
    def capture(self, mode: str = "som", app: Optional[str] = None, pid: Optional[int] = None,
                window_id: Optional[int] = None) -> CaptureResult:
        return self._call("capture", mode=mode, app=app, pid=pid, window_id=window_id)

    def click(self, **kwargs: Any) -> ActionResult:
        return self._call("click", **kwargs)

    def drag(self, **kwargs: Any) -> ActionResult:
        return self._call("drag", **kwargs)

    def scroll(self, **kwargs: Any) -> ActionResult:
        return self._call("scroll", **kwargs)

    def type_text(self, text: str, **kwargs: Any) -> ActionResult:
        return self._call("type_text", text, **kwargs)

    def key(self, keys: str, **kwargs: Any) -> ActionResult:
        return self._call("key", keys, **kwargs)

    def set_value(self, value: str, element: Optional[int] = None) -> ActionResult:
        return self._call("set_value", value, element)

    def list_apps(self) -> list[dict[str, Any]]:
        return self._call("list_apps")

    def list_windows(self) -> list[dict[str, Any]]:
        return self._call("list_windows")

    def focus_app(self, app: str, raise_window: bool = False) -> ActionResult:
        return self._call("focus_app", app, raise_window)
