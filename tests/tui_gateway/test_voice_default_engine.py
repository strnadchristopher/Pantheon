"""G6: one click starts live voice; the gateway picks the engine and falls through ones that cannot start."""
import asyncio
from types import SimpleNamespace

from tui_gateway import native_voice, voice_default


def _voice(home, frames, monkeypatch, outcomes, tried):
    async def attempt(self, stream, recent):
        tried.append(self.engine)
        outcome = outcomes.get(self.engine, 'no_key')
        if outcome == 'started':
            self.started = True
            return 'closed', {}
        return outcome, {}

    async def write(frame):
        frames.append(frame)
        return True

    monkeypatch.setattr(native_voice.NativeVoice, '_attempt', attempt)
    monkeypatch.setattr(native_voice.NativeVoice, '_attached', lambda self: True)
    connection = SimpleNamespace(actor=SimpleNamespace(profile_id=str(home)), subscriptions={})
    return native_voice.NativeVoice(connection, write)


def _call(voice, auto=True, engine='gpt-live'):
    voice.auto, voice.engine, voice.explicit_engine = auto, engine, not auto
    asyncio.run(voice._run(1, []))


def test_auto_falls_through_engines_that_cannot_start_and_remembers_the_one_that_did(tmp_path, monkeypatch):
    monkeypatch.setattr(voice_default, 'pinned', lambda home: None)
    frames, tried = [], []
    voice = _voice(tmp_path, frames, monkeypatch, {'grok-live': 'started', 'gpt-live': 'api_key_rejected'}, tried)
    assert voice_default.describe(tmp_path)['engine'] == 'chatgpt-live'
    _call(voice)
    assert tried == ['chatgpt-live', 'gpt-live', 'grok-live']
    assert frames == [{'audio_in': 'closed', 'stream': 1, 'reason': 'closed'}]
    assert voice_default.last_used(tmp_path) == 'grok-live'
    assert voice_default.describe(tmp_path) | {'fallbacks': None} == {
        'engine': 'grok-live', 'label': 'Grok', 'source': 'last_used', 'fallbacks': None}
    tried.clear()
    _call(voice)
    assert tried == ['grok-live']  # the next click starts with the engine that worked


def test_a_pinned_engine_goes_first_and_nothing_usable_reports_the_last_reason(tmp_path, monkeypatch):
    monkeypatch.setattr(voice_default, 'pinned', lambda home: 'gemini-live')
    frames, tried = [], []
    voice = _voice(tmp_path, frames, monkeypatch, {}, tried)
    _call(voice)
    assert tried[0] == 'gemini-live' and set(tried) == set(voice_default.ORDER)
    assert frames[-1]['reason'] == 'no_key' and voice_default.last_used(tmp_path) is None


def test_a_vendor_that_refuses_the_session_for_good_stops_the_walk(tmp_path, monkeypatch):
    monkeypatch.setattr(voice_default, 'pinned', lambda home: None)
    frames, tried = [], []
    voice = _voice(tmp_path, frames, monkeypatch, {'chatgpt-live': 'unauthorized'}, tried)
    _call(voice)
    assert tried == ['chatgpt-live'] and frames[-1]['reason'] == 'unauthorized'


def test_a_named_engine_is_the_only_one_tried(tmp_path, monkeypatch):
    frames, tried = [], []
    voice = _voice(tmp_path, frames, monkeypatch, {}, tried)
    _call(voice, auto=False, engine='gemini-live')
    assert tried == ['gemini-live'] and voice_default.last_used(tmp_path) is None


def test_the_open_frame_opts_in_with_auto_engine_and_keeps_a_named_engine(monkeypatch):
    voice = native_voice.NativeVoice(SimpleNamespace(actor=SimpleNamespace(profile_id='/x'), subscriptions={}),
                                     None)
    started = []
    monkeypatch.setattr(native_voice.NativeVoice, '_authorize', lambda self, sid: True)
    monkeypatch.setattr(native_voice.NativeVoice, '_run', lambda self, stream, recent: started.append(self.auto)
                        or asyncio.sleep(0))
    voice.connection.subscriptions = {'s': 'sub'}

    async def open_with(**fields):
        voice._reset()
        await voice.handle({'voice_live': 'open', 'stream': 1, 'session_id': 's', **fields})
        await asyncio.sleep(0)
    asyncio.run(open_with(auto_engine=True))
    asyncio.run(open_with(auto_engine=True, engine='grok-live'))
    asyncio.run(open_with())
    assert started == [True, False, False]


def test_auto_voice_reads_the_live_mode_written_by_settings(tmp_path, monkeypatch):
    from hermes_cli import config

    monkeypatch.setattr(config, 'load_config', lambda: {'voice': {'voice_chat_mode': 'gemini-live'}})
    result = voice_default.describe(tmp_path)
    assert result['source'] == 'settings'
    assert result['engine'] == result['fallbacks'][0] == 'gemini-live'
