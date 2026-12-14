"""The gateway's Gemini Live bridge (speech/voice/native_gemini.py): captions and hand-offs.

Upstream #168913 fixed these in the Electron transport (gemini-live.ts, gemini-live-captions.ts);
Pantheon runs Gemini Live in the gateway, so the same behaviour is pinned here.
"""

import asyncio
import struct
from unittest.mock import AsyncMock

from speech.voice.native_gemini import CaptionFilter, GeminiVoice


def _said(chunks):
    captions = CaptionFilter()
    return "".join(captions.push(chunk, with_audio) for chunk, with_audio in chunks) + captions.end()


def test_a_leak_split_before_its_brace_never_reaches_a_caption():
    assert _said([
        ("conditions in Tokyo for you.াবাদcall", False),
        (":ask_hermes{request:What", False),
        ("'s the weather}", False),
        (" One moment.", True),
    ]) == "conditions in Tokyo for you. One moment."


def test_a_leak_that_never_closes_ends_at_speech_with_audio_or_after_200_characters():
    assert _said([("call:ask_hermes{request:What's the weather", False),
                  (" I'll check that for you.", True)]) == " I'll check that for you."
    assert _said([("call:ask_hermes{request:", False), ("x" * 210, False),
                  (" Here it is.", False)]) == " Here it is."


def test_a_word_that_only_looks_like_the_start_of_a_call_is_spoken_one_chunk_later():
    assert _said([("I will call", True), (" you back.", True)]) == "I will call you back."
    assert _said([("Give them a call", True)]) == "Give them a call"
    assert _said([("<no speech>{x}Okay.", True)]) == "Okay."


def _voice():
    return GeminiVoice(AsyncMock(), {})


def _utterance(stream):
    for _ in range(10):
        stream.clock.feed(struct.pack("<480h", *([5000] * 480)))
    for _ in range(36):
        stream.clock.feed(bytes(960))


def test_tool_call_text_leaked_into_the_output_transcription_is_not_captioned():
    """Recorded live (upstream lvf-s2-04): this chunk arrived beside Gemini's second ask_hermes."""
    async def scenario():
        stream = _voice()
        for text in ("I'll check the current weather ", "conditions in Tokyo for you.",
                     "াবাদcall:ask_hermes{request:What's the weather", " in Tokyo",
                     " right now?}", " One moment."):
            await stream.receive({"serverContent": {"outputTranscription": {"text": text}}})
        said = "".join(event["delta"] for event in stream.events
                       if event["type"] == "session.output_transcript.delta")
        assert said == "I'll check the current weather conditions in Tokyo for you. One moment."

    asyncio.run(scenario())


def test_an_interruption_inside_an_unfinished_leak_does_not_hide_the_next_reply():
    async def scenario():
        stream = _voice()
        await stream.receive({"serverContent": {"outputTranscription": {"text": "call:ask_hermes{request:What"}}})
        await stream.receive({"serverContent": {"interrupted": True}})
        await stream.receive({"serverContent": {"outputTranscription": {"text": "Sorry, where were we?"}}})
        assert [event["delta"] for event in stream.events] == ["Sorry, where were we?"]

    asyncio.run(scenario())


def _result(text):
    return {"type": "session.commentary.append", "delegation_id": "call", "content": text, "final": True}


def _results_sent(stream):
    return [call.args[0] for call in stream.socket.send.await_args_list if "[Task result]" in call.args[0]]


def test_a_result_waits_for_the_reply_to_the_previous_one_so_the_whole_answer_is_said():
    """Upstream #168938: text sent before Gemini's reply to the previous text starts interrupts
    it, so only the last part of Hermes' answer was said."""
    async def scenario():
        stream = _voice()
        await stream.append(_result("Lisbon and Rome are tied."))
        await stream.append(_result("Madrid is cooler."))
        assert len(_results_sent(stream)) == 1  # the reply has not started yet
        audio = {"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": ""}}
        await stream.receive({"serverContent": {"modelTurn": {"parts": [audio]}}})
        assert len(_results_sent(stream)) == 1  # the reply is being said
        await stream.receive({"serverContent": {"turnComplete": True}})
        assert len(_results_sent(stream)) == 2

    asyncio.run(scenario())


def test_a_result_still_goes_out_when_no_reply_to_the_previous_one_starts(monkeypatch):
    from speech.voice import native_gemini

    clock = [100.0]
    monkeypatch.setattr(native_gemini, "monotonic", lambda: clock[0])

    async def scenario():
        stream = _voice()
        await stream.append(_result("First."))
        await stream.append(_result("Second."))
        assert len(_results_sent(stream)) == 1
        clock[0] += 3.5
        await stream.append(_result("Third."))
        assert len(_results_sent(stream)) == 2  # bounded: the queue never strands

    asyncio.run(scenario())


def test_a_repeated_hand_off_for_one_request_is_delegated_once():
    """Gemini sometimes calls ask_hermes twice ~0.9 s apart for one request. Upstream's second
    submit interrupted the first turn ("Your request was not processed"). Here the utterance is
    delegated once; the second call is acknowledged and never becomes a second request."""
    async def scenario():
        stream = _voice()
        _utterance(stream)
        await stream.receive({"toolCall": {"functionCalls": [{"name": "ask_hermes", "id": "first"}]}})
        await stream.receive({"serverContent": {"inputTranscription": {
            "text": "What's the weather in Tokyo?", "finished": True}}})
        await stream.receive({"toolCall": {"functionCalls": [{"name": "ask_hermes", "id": "second"}]}})
        await stream.receive({"serverContent": {"inputTranscription": {
            "text": "What's the weather in Tokyo?", "finished": True}}})
        await stream.receive({"serverContent": {"turnComplete": True}})
        delegations = [event for event in stream.events if event["type"] == "session.delegation.created"]
        assert [event["delegation"]["id"] for event in delegations] == ["first"]

    asyncio.run(scenario())
