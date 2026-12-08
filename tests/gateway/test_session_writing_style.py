"""Writing style through the canonical desktop/TUI socket, with local fake inference."""

import asyncio
import json

import hermes_yaml as yaml
import pytest

from agent.writing_style import KEY, START, VERSION, render
from tests.gateway.fixtures.local_recovery_probe import rpc, websocket
from tests.gateway.test_session_busy_controls import owner, settled


@pytest.mark.platforms("linux")
def test_settings_provenance_session_pin_and_reset_through_the_owner(tmp_path):
    with owner(tmp_path) as (home, peer, desc):
        path = home / "writing-style" / "profile.json"
        path.parent.mkdir()
        block = render(["Use natural contractions."])
        path.write_text(json.dumps({"version": VERSION, "samples": [], "profile": {"block": block}}))

        async def probe():
            async with websocket(home, desc) as ws:
                desc_reply = await rpc(ws, "runtime.describe")
                assert "writing-style-v1" in desc_reply["result"]["capabilities"]
                assert (await rpc(ws, "config.get", key=KEY))["result"] == {"value": True, "prompt": block}
                sid = (await rpc(ws, "session.create", request_id="style-on", source="gui",
                                 toolsets=[]))["result"]["session_id"]

                async def send(key, text, **extra):
                    reply = await rpc(ws, "prompt.submit", session_id=sid, input_id=key, text=text, **extra)
                    assert "result" in reply, reply
                    return reply["result"]

                first = await send("typed", "hey, i can't do this yet!", typed_style=True)
                await settled(home)
                assert (await send("typed", "hey, i can't do this yet!", typed_style=True))["admission_id"] == first["admission_id"]
                await send("unknown", "Unattributed text has no evidence.")
                await settled(home)
                assert len(json.loads(path.read_text())["samples"]) == 1
                assert "can't do this" not in path.read_text()
                assert block in str(peer.requests[0]["messages"][0]["content"])

                # Reads and reset work during an active turn without claiming another inference slot.
                await send("block", "BLOCK_REDIRECT")
                assert await asyncio.to_thread(peer.blocked.wait, 15)
                view = await rpc(ws, "slash.exec", session_id=sid, command="talk-like-me view")
                assert view["result"]["output"] == block
                off = await rpc(ws, "config.set", key=KEY, value=False)
                assert off["result"] == {"key": KEY, "value": False, "prompt": ""}
                assert yaml.safe_load((home / "config.yaml").read_text())["agent"]["talk_like_me"] is False
                reset = await rpc(ws, "slash.exec", session_id=sid, command="talk-like-me reset")
                assert "reset" in reset["result"]["output"]
                assert not path.exists()
                peer.release.set()
                await settled(home)

                await send("still-pinned", "The current conversation stays pinned.", typed_style=True)
                await settled(home)
                assert block in str(peer.requests[-1]["messages"][0]["content"])
                assert not path.exists()
                sid = (await rpc(ws, "session.create", request_id="style-off", source="gui",
                                 toolsets=[]))["result"]["session_id"]
                await send("off", "A fresh conversation has the saved setting.", typed_style=True)
                await settled(home)
                assert START not in str(peer.requests[-1]["messages"][0]["content"])
                assert not path.exists()
                assert (await rpc(ws, "config.get", key=KEY))["result"] == {"value": False, "prompt": ""}
                assert (await rpc(ws, "config.set", key=KEY, value=True))["result"] == {
                    "key": KEY, "value": True, "prompt": ""}
                assert yaml.safe_load((home / "config.yaml").read_text())["agent"]["talk_like_me"] is True

        asyncio.run(probe())
