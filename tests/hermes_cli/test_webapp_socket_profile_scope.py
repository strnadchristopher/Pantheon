"""A Webapp profile ticket requires an authority for its own profile."""
import asyncio
import json
from types import SimpleNamespace

from starlette.websockets import WebSocketDisconnect


class _Socket:
    """An accepted ``/api/ws`` connection carrying what the upgrade gate stamps on a Webapp ticket."""

    def __init__(self, authority, frames, ticket_home=None):
        self.app = SimpleNamespace(state=SimpleNamespace(session_authority=authority))
        self.scope, self.client, self.closed, self.sent = {}, None, None, []
        self._hermes_auth_identity = {"user_id": "owner", "provider": "session-token"}
        self._hermes_ticket_profile_home = None if ticket_home is None else str(ticket_home)
        self._frames = [json.dumps(frame) for frame in frames]
        self._answered = asyncio.Event()

    async def accept(self, subprotocol=None):
        pass

    async def close(self, code=None):
        self.closed = code

    async def send_text(self, text):
        frame = json.loads(text)
        self.sent.append(frame)
        if frame.get("id") is not None:
            self._answered.set()

    async def receive_text(self):
        if self._frames:
            return self._frames.pop(0)
        await asyncio.wait_for(self._answered.wait(), 20)
        raise WebSocketDisconnect(1000)

    def reply(self, req_id):
        return next(frame for frame in self.sent if frame.get("id") == req_id)


def test_a_profile_ticket_with_no_authority_bound_is_refused_not_served_as_the_launch_profile(tmp_path, monkeypatch):
    from hermes_cli.web_routers import chat_ws

    async def allowed(*_args, **_kwargs):
        return True

    profile = tmp_path / "profiles" / "b"
    profile.mkdir(parents=True)
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(chat_ws, "_close_unless_sidecar_allowed", allowed)
    ws = _Socket(None, [{"jsonrpc": "2.0", "id": "setup", "method": "setup.status", "params": {}}], profile)

    asyncio.run(chat_ws.gateway_ws(ws))

    assert ws.closed == 1013
    assert ws.sent == []
