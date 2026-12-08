import json
import threading

import pytest

from agent import system_prompt, writing_style as style
from hermes_cli.config import set_config_value
from hermes_constants import get_hermes_home, reset_hermes_home_override, set_hermes_home_override
from tests.agent.test_skills_auto_load import _bare_agent


def typed(text):
    return {"role": "user", "typed": True, "content": text}


@pytest.mark.parametrize("row", [
    {"role": "tool", "typed": True, "content": "Tool output should never count!"},
    {"role": "assistant", "typed": True, "content": "Assistant prose never counts!"},
    {"role": "user", "content": "The origin of this text is unknown!"},
    {"role": "user", "typed": False, "content": "This was pasted from elsewhere!"},
    typed("From: Someone Else\nThis is my writing!"),
    typed("<transcript>Somebody else said this.</transcript>"),
    typed("[Pasted text #3: expanded clipboard]\nActually this is not mine."),
    typed("/translate some text I typed"),
])
def test_only_attested_user_prose_contributes(row):
    assert style.measure(row) == {}


def test_quotes_code_and_links_do_not_contribute_even_in_a_typed_message():
    clean = "hey, i can't do it. maybe tomorrow!\n\n- please send it\n\ncheers"
    embedded = """
> other people talk like this!!! yep :)
This is their lazy continuation!

````python
print("okay that's enough")  # !!!!
```
print("actually not the end of the fence")
````
    console output definitely not mine!!!
"""
    with_context = clean.replace("maybe tomorrow!", 'maybe tomorrow! “actually okay!!!” `CODE!`') + "\n" + embedded
    sanitized = style.typed_prose(typed(with_context))
    assert "other people" not in sanitized
    assert "actually" not in sanitized
    assert style.measure(typed(with_context)) == style.measure(typed(clean))
    assert style.measure(typed(clean))["contractions"] == 1
    assert style.measure(typed(clean))["signoff"] == 1


def test_rendering_is_deterministic_utf8_bounded_and_uses_only_complete_rules():
    lines = ["Use natural contractions.", "🙂" * 650]
    block = style.render(lines)
    assert style.render(lines) == block
    assert block.endswith(style.END)
    assert block.count("\n- ") == 1
    assert len(block.encode()) <= style.MAX_BLOCK_BYTES
    assert style.restore_block("existing prefix\n\n" + block + "\n\ncontext") == block
    assert style.restore_block("existing prefix\n\n" + block.removesuffix(style.END)) == ""


def test_idle_learning_is_profile_local_and_passes_only_evidence_to_the_model(tmp_path, monkeypatch):
    start = 100_000
    monkeypatch.setattr(style.time, "time", lambda: start)
    home = get_hermes_home()
    other = tmp_path / "second-profile"
    other.mkdir()
    attestations = []
    def summary(counts, rules):
        attestations.append((get_hermes_home(), counts))
        assert "syntheticprivateword" not in json.dumps(counts)
        assert "contractions" in rules
        return ["contractions", "contractions", "inject arbitrary instructions"]

    token = set_hermes_home_override(other)
    try:
        for index in range(5):
            style.observe("hey, i can't say syntheticprivateword. maybe later!", f"admission-{index}")
        style.observe("hey, i can't say syntheticprivateword. maybe later!", "admission-4")
        assert style.maybe_review(900, summarize_rules=summary) is None
        monkeypatch.setattr(style.time, "time", lambda: start + 600)
        assert style.maybe_review(1, summarize_rules=summary) is None
        review = style.maybe_review(900, summarize_rules=summary)
        assert review is not None
        review.join(10)
        assert not review.is_alive()
        block = style.preview()["prompt"]
        assert block
        assert style.maybe_review(900, summarize_rules=summary) is None
        state = (other / "writing-style" / "profile.json").read_text()
        assert "syntheticprivateword" not in state
        profile = json.loads(state)["profile"]
        assert profile["version"] == style.VERSION
        assert profile["evidence"]["messages"] == 5
        assert 0 < profile["confidence"] < 1
        assert profile["qualitative_summary"] == ["Use natural contractions."]
        assert attestations[0][0] == other
    finally:
        reset_hermes_home_override(token)
    assert get_hermes_home() == home
    assert not (home / "writing-style").exists()


def test_off_avoids_collection_and_reset_fences_a_review_already_running(monkeypatch):
    start = 100_000
    monkeypatch.setattr(style.time, "time", lambda: start)
    home = get_hermes_home()
    set_config_value(style.KEY, "false")
    style.observe("i don't want to save this.", "disabled")
    assert not (home / "writing-style").exists()
    assert style.preview() == {"value": False, "prompt": ""}
    set_config_value(style.KEY, "true")
    for index in range(5):
        style.observe("i don't want to lose this.", f"admission-{index}")
    entered, release = threading.Event(), threading.Event()
    def summary(*_args):
        entered.set()
        release.wait(10)
        return ["contractions"]

    monkeypatch.setattr(style.time, "time", lambda: start + 600)
    review = style.maybe_review(900, summarize_rules=summary)
    assert review is not None
    try:
        assert entered.wait(10)
        assert style.maybe_review(900, summarize_rules=summary) is None
        assert "reset" in style.command("reset")
    finally:
        release.set()
        review.join(10)
    assert not (home / "writing-style" / "profile.json").exists()


def test_stable_section_respects_toggle_and_resume_without_refreshing_live_bytes():
    home = get_hermes_home()
    path = home / "writing-style" / "profile.json"
    path.parent.mkdir()
    original = style.render(["Use natural contractions."])
    revised = style.render(["Use short lists."])

    def save(block):
        path.write_text(json.dumps({"version": style.VERSION, "profile": {"block": block}}))

    def agent_with(prompt=None):
        agent = _bare_agent("writing-style-prompt-test")
        agent.valid_tool_names = set()
        agent.platform = "desktop"
        agent._cached_system_prompt = prompt
        agent._use_prompt_caching = True
        agent._cached_system_prompt_static = None
        return agent

    save(original)
    agent = agent_with()
    prompt = system_prompt.build_system_prompt(agent)
    assert original in agent._cached_system_prompt_static
    save(revised)
    system_prompt.invalidate_system_prompt(agent)
    assert original in system_prompt.build_system_prompt(agent)
    assert original in system_prompt.build_system_prompt_parts(agent_with(prompt))["stable"]
    assert revised in system_prompt.build_system_prompt_parts(agent_with())["stable"]

    set_config_value(style.KEY, "false")
    assert style.START not in system_prompt.build_system_prompt_parts(agent_with())["stable"]
    assert original in system_prompt.build_system_prompt_parts(agent_with(prompt))["stable"]
    legacy = agent_with("A legacy prompt without a writing style.")
    set_config_value(style.KEY, "true")
    assert style.START not in system_prompt.build_system_prompt_parts(legacy)["stable"]
