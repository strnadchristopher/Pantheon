"""Regression: _process_message_background must notify the user when a turn
raises a BaseException such as SystemExit/KeyboardInterrupt (#86651).

The handler is fire-and-forget (create_task, never awaited). Before the fix
its except chain caught only asyncio.CancelledError and Exception, so a
SystemExit escaping from a turn (e.g. a plugin/library calling sys.exit()
inside a tool call or the summary-LLM path) skipped the user-facing failure
notification and surfaced only as a "Task exception was never retrieved" log
line — radio silence for the user.

The fix catches BaseException: the failure notification is sent first, then
SystemExit/KeyboardInterrupt are re-raised so the loop's own shutdown
semantics are preserved, while other BaseExceptions stay contained.
"""

from __future__ import annotations

import asyncio
import contextvars
import threading

import pytest

from agent.i18n import t
from gateway.config import Platform, PlatformConfig
from gateway.platforms.base import BasePlatformAdapter
from gateway.platforms.event import MessageEvent, MessageType
from gateway.session import SessionSource, build_session_key


class _ProbeAdapter(BasePlatformAdapter):
    """Minimal concrete adapter that records deliveries."""

    def __init__(self) -> None:
        super().__init__(PlatformConfig(enabled=True, token="x"), Platform.SLACK)
        self.sent: list[str] = []

    async def start(self):  # pragma: no cover - unused
        pass

    async def stop(self):  # pragma: no cover - unused
        pass

    async def connect(self):  # pragma: no cover - unused
        pass

    async def disconnect(self):  # pragma: no cover - unused
        pass

    async def get_chat_info(self, chat_id):  # pragma: no cover - unused
        return {}

    async def send(self, chat_id, content, reply_to=None, metadata=None):
        self.sent.append(content)

        class _R:
            success = True
            message_id = "m1"

        return _R()

    async def send_typing(self, chat_id, metadata=None):  # pragma: no cover - unused
        pass


def _source() -> SessionSource:
    return SessionSource(
        platform=Platform.SLACK,
        user_id="U1",
        chat_id="C1",
        user_name="tester",
        chat_type="channel",
    )


def _make_adapter(handler) -> _ProbeAdapter:
    adapter = _ProbeAdapter()
    adapter.set_message_handler(handler)
    return adapter


def _raising_handler(exc: BaseException):
    async def handler(event):
        raise exc

    return handler


def _event() -> MessageEvent:
    return MessageEvent(text="hello", message_type=MessageType.TEXT, source=_source())


@pytest.mark.asyncio
async def test_system_exit_from_turn_notifies_user_and_is_reraised():
    """A SystemExit escaping a turn must still deliver the user-facing
    failure notification AND propagate (shutdown semantics preserved)."""
    adapter = _make_adapter(_raising_handler(SystemExit(1)))
    event = _event()

    with pytest.raises(SystemExit):
        await adapter._process_message_background(event, build_session_key(event.source))

    assert adapter.sent, "platform send must be called on SystemExit"


@pytest.mark.asyncio
async def test_keyboard_interrupt_from_turn_notifies_user_and_is_reraised():
    """KeyboardInterrupt is handled like SystemExit: notify, then re-raise."""
    adapter = _make_adapter(_raising_handler(KeyboardInterrupt()))
    event = _event()

    with pytest.raises(KeyboardInterrupt):
        await adapter._process_message_background(event, build_session_key(event.source))

    assert adapter.sent, "platform send must be called on KeyboardInterrupt"


@pytest.mark.asyncio
async def test_plain_exception_still_notifies_without_propagating():
    """Ordinary Exception behavior is unchanged: notify, do NOT propagate."""
    adapter = _make_adapter(_raising_handler(RuntimeError("boom")))
    event = _event()

    await adapter._process_message_background(event, build_session_key(event.source))

    assert adapter.sent, "platform send must be called on a plain Exception"


@pytest.mark.asyncio
@pytest.mark.parametrize("suppressed", [False, True])
async def test_turn_exception_text_stays_in_log_not_chat(tmp_path, monkeypatch, caplog, suppressed):
    """Exception text can carry provider credentials (#38012): the traceback stays
    server-side and chat gets only a generic notice, whatever the warning policy."""
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    (tmp_path / "config.yaml").write_text(
        f"display: {{suppress_warning_notifications: {str(suppressed).lower()}}}")
    secret = "sk-proj-" + "A1b2C3d4E5f6G7h8I9j0" * 2
    adapter = _make_adapter(_raising_handler(
        PermissionError(f"Incorrect API key provided: {secret}")))
    event = _event()

    await adapter._process_message_background(event, build_session_key(event.source))

    assert len(adapter.sent) == 1
    reply = adapter.sent[0]
    assert reply == t("gateway.notify.turn_error" if suppressed else "gateway.errors.generic_failed")
    assert secret not in reply
    assert "Incorrect API key" not in reply and "PermissionError" not in reply
    assert "Incorrect API key provided" in caplog.text


_SCOPE: contextvars.ContextVar[str] = contextvars.ContextVar("turn_scope", default="")


@pytest.mark.parametrize("scoped", [False, True])
def test_turn_closed_by_another_thread_only_unwinds(monkeypatch, scoped):
    """Garbage collection closes a turn its loop left behind, on any thread and under any lock. Sending
    the error notice or authorizing the sender from there looked the platform up in the plugin registry
    and deadlocked plugin discovery. ``scoped``: resetting a context variable outside the turn's context
    turns the close into a ``ValueError``, which must not read as a failed turn either."""
    unwound: list[bool] = []

    async def handler(event):
        token = _SCOPE.set("turn")
        try:
            await asyncio.Event().wait()
        finally:
            unwound.append(True)
            if scoped:
                _SCOPE.reset(token)

    adapter = _make_adapter(handler)
    event = _event()
    turn = adapter._process_message_in_task(event, build_session_key(event.source))
    calls: list[str] = []

    async def start_and_leave():
        task = asyncio.create_task(turn)
        while turn.cr_await is None or not adapter._active_sessions:
            await asyncio.sleep(0)
        for _ in range(5):
            await asyncio.sleep(0)
        for name in ("warning_text", "_release_turn_marker", "_run_processing_hook", "_stop_typing_refresh"):
            monkeypatch.setattr(adapter, name, lambda *a, _name=name, **k: calls.append(_name))
        return task

    loop = asyncio.new_event_loop()
    task = loop.run_until_complete(start_and_leave())
    errors: list[BaseException] = []

    def close():
        try:
            turn.close()
        except BaseException as exc:
            errors.append(exc)

    closer = threading.Thread(target=close)
    closer.start()
    closer.join(10)
    assert not closer.is_alive()
    assert unwound == [True], "the turn must have been waiting in its handler"
    assert calls == [] and adapter.sent == []
    assert [type(e) for e in errors] == ([ValueError] if scoped else [])
    task._log_destroy_pending = False
    loop.close()
