"""The composer's next-prompt suggestion stays one short, safe line and costs one bounded call."""
from agent import helper_model, next_prompt


def test_clean_keeps_one_plain_line():
    assert next_prompt.clean('"Run the tests again"\nbecause…') == 'Run the tests again'
    assert next_prompt.clean('Next message: open a PR') == 'open a PR'


def test_clean_refuses_none_commands_echoes_and_long_lines():
    assert next_prompt.clean('NONE') is None
    assert next_prompt.clean('none.') is None
    assert next_prompt.clean('/yolo') is None
    assert next_prompt.clean('!rm -rf build') is None
    assert next_prompt.clean('fix it', last_user='Fix  it') is None
    assert next_prompt.clean('x' * (next_prompt.MAX_CHARS + 1)) is None
    assert next_prompt.clean('') is None


def test_prompt_reads_only_a_clipped_last_exchange():
    prompt = next_prompt.build_user_prompt('q' * 5000, 'z' * 5000 + 'END')
    assert prompt.count('q') == next_prompt._USER_CHARS
    assert 'END' in prompt  # the reply's tail, where the question to the person usually is
    assert len(prompt) < next_prompt._USER_CHARS + next_prompt._REPLY_CHARS + 200


def test_suggest_is_one_bounded_call(monkeypatch):
    calls = []

    def complete(config, messages, *, timeout, max_tokens, quota=None):
        calls.append((timeout, max_tokens, len(messages)))
        return 'Ship it', {}

    monkeypatch.setattr(helper_model, 'complete', complete)
    assert next_prompt.suggest({}, 'Is it ready?', 'All checks pass.') == 'Ship it'
    assert calls == [(next_prompt.SUGGEST_TIMEOUT_S, next_prompt.MAX_TOKENS, 2)]


def test_suggest_is_quiet_without_an_exchange_or_a_helper(monkeypatch):
    def unavailable(*args, **kwargs):
        raise helper_model.HelperUnavailable('none offered')

    monkeypatch.setattr(helper_model, 'complete', unavailable)
    assert next_prompt.suggest({}, 'hi', 'hello') is None
    assert next_prompt.suggest({}, '', 'hello') is None
    assert next_prompt.suggest({}, 'hi', '   ') is None
