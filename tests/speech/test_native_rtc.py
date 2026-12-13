"""Exercise the native subscription transport against a real loopback peer."""

import asyncio
import base64
import importlib
import json
import logging
import math
import struct
import sys
from fractions import Fraction
from itertools import pairwise

import pytest


def _tone(rate, frequency):
    return [round(7000 * math.sin(2 * math.pi * frequency * i / rate))
            for i in range(rate // 50)]


@pytest.fixture
def rtc(monkeypatch):
    aiortc = pytest.importorskip("aiortc")
    av = pytest.importorskip("av")
    ice = pytest.importorskip("aioice.ice")
    monkeypatch.setattr(ice, "get_host_addresses", lambda **_: ["127.0.0.1"])
    return aiortc, av


class _Provider:
    def __init__(self, rtc):
        aiortc, av = rtc
        self.aiortc = aiortc
        self.peer = aiortc.RTCPeerConnection(aiortc.RTCConfiguration(iceServers=[]))
        self.commands = asyncio.Queue()
        self.mic = asyncio.get_running_loop().create_future()
        self.channel_open = asyncio.Event()
        self.channel_closed = asyncio.Event()
        self.speaker = self._speaker(aiortc, av)
        self.peer.addTrack(self.speaker)
        self.peer.on("track", self.mic.set_result)
        self.peer.on("datachannel", self._accept_channel)

    @staticmethod
    def _speaker(aiortc, av):
        class Speaker(aiortc.AudioStreamTrack):
            frequency = 0

            async def recv(self):
                clock = await super().recv()
                samples = _tone(48000, self.frequency)
                stereo = [sample for sample in samples for _ in range(2)]
                frame = av.AudioFrame(format="s16", layout="stereo", samples=960)
                frame.planes[0].update(struct.pack("=1920h", *stereo))
                frame.sample_rate = 48000
                frame.pts = clock.pts * 6
                frame.time_base = Fraction(1, 48000)
                return frame

        return Speaker()

    def _accept_channel(self, channel):
        self.channel = channel
        channel.on("message", self._command)
        channel.on("open", self.channel_open.set)
        channel.on("close", self.channel_closed.set)
        if channel.readyState == "open":
            self.channel_open.set()

    def _command(self, raw):
        command = json.loads(raw)
        self.commands.put_nowait(command)
        if command["type"] == "session.close":
            self.send(type="session.closed", reason="client_requested", usage={"seconds": 1})

    def send(self, **event):
        self.channel.send(json.dumps(event))

    async def negotiate(self, offer):
        assert "m=audio " in offer and "m=application " in offer
        if "127.0.0.1" not in offer or "typ srflx" in offer:
            pytest.fail("The offer must gather only loopback ICE candidates", pytrace=False)
        await self.peer.setRemoteDescription(self.aiortc.RTCSessionDescription(offer, "offer"))
        await self.peer.setLocalDescription(await self.peer.createAnswer())
        return self.peer.localDescription.sdp


def test_rtc_requires_provider_started_and_preserves_the_live_dialect(rtc):
    from speech.voice.native_rtc import connect_rtc

    async def exercise():
        provider = _Provider(rtc)
        socket = None
        try:
            async with asyncio.timeout(8):
                socket = await connect_rtc(provider.negotiate)
                await provider.channel_open.wait()
                assert provider.channel.label == "oai-events"
                await socket.send('{"type":"session.start","session":{"instructions":"legacy"}}')
                provider.send(type="session.output_transcript.delta", delta="before start")
                with pytest.raises(TimeoutError):
                    await asyncio.wait_for(socket.recv(), 0.12)
                assert provider.commands.empty()

                provider.send(type="session.started", session={"id": "peer"})
                assert json.loads(await socket.recv()) == {
                    "type": "session.started", "session": {"id": "peer"},
                    "engine": "chatgpt-live", "can_interrupt": False,
                }
                provider.send(type="session.started")
                events = [
                    {"type": "session.input_transcript.delta", "delta": "check the time",
                     "start_ms": 42, "end_ms": 925},
                    {"type": "session.output_transcript.delta", "delta": "Checking", "start_ms": 930},
                    {"type": "session.delegation.created", "offset_ms": 926,
                     "delegation": {"id": "d1", "type": "task", "target": "client"}},
                    {"type": "error", "error": {"code": "context_injection_incomplete",
                                                 "client_event_id": "append_1"}},
                ]
                provider.send(type="response.function_call_arguments.delta", delta="untrusted instructions")
                provider.send(type="session.output_audio.delta", delta="use RTP")
                for event in events:
                    if event["type"] == "session.delegation.created":
                        provider.send(**{**event, "delegation": {**event["delegation"], "request": "untrusted"}})
                    else:
                        provider.send(**event)
                assert [json.loads(await anext(socket)) for _ in events] == events

                for kind in ("session.thinking.append", "session.commentary.append"):
                    event = {"type": kind, "delegation_id": "d1", "event_id": "append_1", "content": "Ready."}
                    await socket.send(json.dumps({**event, "final": True, "extra": "ignored"}))
                    assert await provider.commands.get() == event
                with pytest.raises(ValueError):
                    await socket.send('{"type":"session.interrupt"}')
                assert provider.commands.empty()

                await socket.send('{"type":"session.close"}')
                assert await provider.commands.get() == {"type": "session.close"}
                assert json.loads(await socket.recv()) == {
                    "type": "session.closed", "reason": "client_requested", "usage": {"seconds": 1},
                }
                with pytest.raises(StopAsyncIteration):
                    await anext(socket)
                await provider.channel_closed.wait()
        finally:
            if socket is not None:
                await socket.close()
            await provider.peer.close()

    asyncio.run(exercise())


def test_microphone_burst_preserves_first_and_last_frames(rtc):
    from speech.voice import native_rtc

    async def exercise():
        from collections import deque
        from types import SimpleNamespace

        queue = deque(maxlen=native_rtc._AUDIO_FRAMES)
        socket = SimpleNamespace(_input=queue, _closing=False, _close_task=None, _loop=asyncio.get_running_loop())
        mic = native_rtc._microphone_track(queue, socket._loop)

        async def burst():
            for index in range(1, 17):
                audio = base64.b64encode(struct.pack("<h", index) * 480).decode()
                await native_rtc._RTCSocket._append_audio(socket, audio)

        async with asyncio.timeout(3):
            producer = asyncio.create_task(burst())
            await asyncio.sleep(0)  # producer fills the queue before the first pull
            assert not producer.done()
            for index in range(1, 17):
                frame = await mic.recv()
                assert struct.unpack_from("=h", frame.planes[0])[0] == index
            await producer

    asyncio.run(exercise())


def test_rtc_converts_duplex_audio_and_discards_idle_and_stale_output(rtc):
    from speech.voice.native_rtc import connect_rtc

    async def exercise():
        provider = _Provider(rtc)
        socket = None
        try:
            async with asyncio.timeout(10):
                socket = await connect_rtc(provider.negotiate)
                await provider.channel_open.wait()
                provider.send(type="session.started")
                assert json.loads(await socket.recv())["type"] == "session.started"
                mic = await provider.mic
                before = await mic.recv()
                assert max(abs(sample) for sample in struct.unpack_from("=1920h", before.planes[0])) < 256
                with pytest.raises(TimeoutError):
                    await asyncio.wait_for(socket.recv(), 0.35)

                provider.speaker.frequency = 600
                audio = base64.b64encode(struct.pack("<480h", *_tone(24000, 400))).decode()
                with pytest.raises(ValueError):
                    await socket.send('{"type":"session.input_audio.append","audio":"AA=="}')
                for _ in range(6):
                    await socket.send(json.dumps({"type": "session.input_audio.append", "audio": audio}))

                while True:
                    received = await mic.recv()
                    samples = struct.unpack_from("=1920h", received.planes[0])[::2]
                    if max(samples) > 1000:
                        assert received.pts > before.pts
                        assert received.sample_rate == 48000
                        assert 5 <= sum(a <= 0 < b for a, b in pairwise(samples)) <= 9
                        break
                event = json.loads(await socket.recv())
                assert event["type"] == "session.output_audio.delta"
                samples = struct.unpack("<480h", base64.b64decode(event["delta"], validate=True))
                assert max(samples) > 1000
                assert 10 <= sum(a <= 0 < b for a, b in pairwise(samples)) <= 13
                assert provider.commands.empty()

                provider.speaker.frequency = 0
                # Leave some voiced output unread while the peer settles back to silence.
                await asyncio.sleep(0.65)  # health: allow HX013 -- Advance past the audio expiry window.
                with pytest.raises(TimeoutError):
                    await asyncio.wait_for(socket.recv(), 0.15)
                waiting = asyncio.create_task(anext(socket))
                await socket.close()
                with pytest.raises(StopAsyncIteration):
                    await waiting
                await provider.channel_closed.wait()
        finally:
            if socket is not None:
                await socket.close()
            await provider.peer.close()

    asyncio.run(exercise())


def test_rtc_reports_control_backlog_and_closes_the_peer(rtc):
    from speech.voice.native_rtc import connect_rtc

    async def exercise():
        provider = _Provider(rtc)
        socket = None
        try:
            async with asyncio.timeout(8):
                socket = await connect_rtc(provider.negotiate)
                await provider.channel_open.wait()
                provider.send(type="session.started")
                assert json.loads(await socket.recv())["type"] == "session.started"
                for i in range(256):
                    provider.send(type="session.input_transcript.delta", delta=str(i))
                await provider.channel_closed.wait()

                delivered = []
                with pytest.raises(ConnectionError, match="backlog"):
                    async for raw in socket:
                        delivered.append(int(json.loads(raw)["delta"]))
                assert 0 < len(delivered) < 256
                assert delivered == list(range(len(delivered)))
        finally:
            if socket is not None:
                await socket.close()
            await provider.peer.close()

    asyncio.run(exercise())


def test_rtc_close_finishes_teardown_when_its_caller_is_cancelled(rtc, monkeypatch):
    from speech.voice.native_rtc import connect_rtc

    async def exercise():
        provider = _Provider(rtc)
        peer_class = rtc[0].RTCPeerConnection
        real_close = peer_class.close
        closing_peer = asyncio.get_running_loop().create_future()
        release = asyncio.Event()

        async def close_after_release(peer):
            if peer is not provider.peer:
                if not closing_peer.done():
                    closing_peer.set_result(peer)
                await release.wait()
            await real_close(peer)

        monkeypatch.setattr(peer_class, "close", close_after_release)
        socket = None
        try:
            async with asyncio.timeout(8):
                socket = await connect_rtc(provider.negotiate)
                await provider.channel_open.wait()
                closing = asyncio.create_task(socket.close())
                peer = await closing_peer
                closing.cancel()
                release.set()
                with pytest.raises(asyncio.CancelledError):
                    await closing
                assert peer.connectionState == "closed"
                await provider.channel_closed.wait()
        finally:
            release.set()
            if socket is not None:
                await socket.close()
            await provider.peer.close()

    asyncio.run(exercise())


@pytest.mark.parametrize("failure", ["callback", "bad_sdp", "cancelled"])
def test_rtc_releases_the_peer_when_negotiation_fails(rtc, monkeypatch, caplog, failure):
    from speech.voice.native_rtc import connect_rtc

    aiortc, _ = rtc
    peers = []
    init = aiortc.RTCPeerConnection.__init__

    def track_peer(peer, *args, **kwargs):
        init(peer, *args, **kwargs)
        peers.append(peer)

    monkeypatch.setattr(aiortc.RTCPeerConnection, "__init__", track_peer)
    caplog.set_level(logging.DEBUG, logger="aiortc.rtcpeerconnection")

    async def exercise():
        called = asyncio.Event()
        refused = RuntimeError("negotiation refused")

        async def negotiate(offer):
            assert "a=ice-pwd:" in offer
            called.set()
            if failure == "callback":
                raise refused
            if failure == "bad_sdp":
                return "malformed answer"
            await asyncio.Event().wait()

        async with asyncio.timeout(8):
            if failure == "cancelled":
                connecting = asyncio.create_task(connect_rtc(negotiate))
                await called.wait()
                connecting.cancel()
                with pytest.raises(asyncio.CancelledError):
                    await connecting
            elif failure == "callback":
                with pytest.raises(RuntimeError) as caught:
                    await connect_rtc(negotiate)
                assert caught.value is refused
            else:
                with pytest.raises(ValueError):
                    await connect_rtc(negotiate)
        assert len(peers) == 1 and peers[0].connectionState == "closed"
        assert "a=ice-pwd:" not in caplog.text
        assert "malformed answer" not in caplog.text

    asyncio.run(exercise())


def test_rtc_imports_without_optional_webrtc_dependencies(monkeypatch):
    from speech.voice import native_rtc

    async def negotiate(_offer):
        pytest.fail("The negotiator ran without aiortc")

    monkeypatch.setitem(sys.modules, "aiortc", None)
    importlib.reload(native_rtc)
    with pytest.raises(ImportError):
        asyncio.run(native_rtc.connect_rtc(negotiate))
