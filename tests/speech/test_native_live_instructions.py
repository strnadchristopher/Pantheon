"""The desktop's native GPT-Live call gets the same persona as every other live engine."""

from speech.voice import live
from speech.voice.live_policy import LIVE_PERSONA


def _voice(monkeypatch, voice):
    monkeypatch.setattr(live, "_voice_section", lambda: voice)


def test_native_instructions_carry_the_shared_persona(monkeypatch):
    """A thin copy without the no-backchannel and full-agent rules let GPT-Live say "Mm." inside a
    spoken request (splitting it) and ask the user for an SSH alias instead of handing it off."""
    _voice(monkeypatch, {})
    instructions = live.native_live_config("Noah", [])["instructions"]
    assert instructions.startswith('Your display name is "Noah".')
    assert LIVE_PERSONA in instructions
    assert "Backchanneling is entirely disallowed" in instructions
    assert "never ask the user for it first" in instructions


def test_native_instructions_carry_the_users_voice_instructions(monkeypatch):
    _voice(monkeypatch, {"instructions": "Always reply in Indonesian.",
                         "gpt_live": {"instructions": "Speak slowly."}})
    instructions = live.native_live_config("Noah", [])["instructions"]
    assert instructions.index(LIVE_PERSONA) < instructions.index("Always reply in Indonesian.")
    assert instructions.index("Always reply in Indonesian.") < instructions.index("Speak slowly.")