"""The native GPT-Live call speaks as the chat's own agent, under the shared live-voice rules."""

from speech.voice import live


def _instructions(monkeypatch, home, voice=None):
    monkeypatch.setattr(live, "_voice_section", lambda: voice or {})
    return live.native_live_config("Noah", [], home)["instructions"]


def test_native_instructions_carry_the_shared_persona(monkeypatch, tmp_path):
    """A thin copy without the no-backchannel and full-agent rules let GPT-Live say "Mm." inside a
    spoken request (splitting it) and ask the user for an SSH alias instead of handing it off."""
    instructions = _instructions(monkeypatch, tmp_path)
    assert instructions.startswith('Your display name is "Noah".')
    assert "Backchanneling is entirely disallowed" in instructions
    assert "Hermes can run commands" in instructions
    assert "never ask the user for it first" in instructions
    assert "Result policy:" in instructions


def test_the_call_is_the_agent_and_answers_what_it_knows(monkeypatch, tmp_path):
    (tmp_path / "SOUL.md").write_text("You are Noah, curious and quietly playful.", encoding="utf-8")
    (tmp_path / "memories").mkdir()
    (tmp_path / "memories" / "USER.md").write_text("Prefers short answers.", encoding="utf-8")
    instructions = _instructions(monkeypatch, tmp_path)
    assert 'You are "Noah", speaking.' in instructions
    assert "You are Hermes, a calm" not in instructions
    assert "quietly playful" in instructions and "Prefers short answers." in instructions
    assert "Answer these yourself, at once" in instructions
    # The shared rules that send every question away are gone, and what follows them is not.
    assert "Never answer one from your own knowledge" not in instructions
    assert "never answer it yourself" not in instructions
    assert "Starting, changing or stopping work Hermes is doing is a request too" in instructions
    assert "When asked how it is going" in instructions


def test_a_credential_in_saved_memory_never_reaches_the_call(monkeypatch, tmp_path):
    (tmp_path / "memories").mkdir()
    secret = "sk-proj-" + "a1B2c3D4e5F6g7H8" * 3
    (tmp_path / "memories" / "MEMORY.md").write_text(f"The key is {secret}", encoding="utf-8")
    assert secret not in _instructions(monkeypatch, tmp_path)


def test_native_instructions_carry_the_users_voice_instructions(monkeypatch, tmp_path):
    instructions = _instructions(monkeypatch, tmp_path, {
        "instructions": "Always reply in Indonesian.", "gpt_live": {"instructions": "Speak slowly."}})
    assert (instructions.index("Result policy:") < instructions.index("Always reply in Indonesian.")
            < instructions.index("Speak slowly."))
