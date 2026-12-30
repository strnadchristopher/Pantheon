"""The pieces behind the desktop session assists that the gateway tests do not reach directly."""
import threading
from types import SimpleNamespace

import pytest

from agent import auto_route, helper_model, prompt_enhancer, title_generator
from hermes_cli import fork_subscriptions as subscriptions
from tests.gateway.test_fork_subscriptions import quota_snapshot

OFFERED = {'claude-max': ['claude-opus-5-5', 'claude-haiku-5-5'], 'claude-1': ['claude-haiku-5-5'],
           'fork-openai': ['gpt-6.2-sol', 'gpt-6-luna']}


def test_titles_leave_the_project_name_to_the_list(monkeypatch):
    seen = {}

    def fake_call(**kwargs):
        seen['prompt'] = kwargs['messages'][0]['content']
        return SimpleNamespace(choices=[SimpleNamespace(
            message=SimpleNamespace(content='{"title": "Gimme: Streak badges on profile"}'), finish_reason='stop')])
    monkeypatch.setattr(title_generator, 'call_llm', fake_call)
    monkeypatch.setattr(title_generator, '_auto_title_enabled', lambda: True)
    assert title_generator.generate_title('add streak badges to the Gimme profile', project='Gimme') == \
        'Streak badges on profile'
    assert '"Gimme" project' in seen['prompt']
    assert title_generator.strip_project_prefix('Gimme / fix login', 'Gimme') == 'Fix login'
    assert title_generator.strip_project_prefix('Gimme', 'Gimme') == 'Gimme'
    assert title_generator.strip_project_prefix('Fix Gimme login', 'Gimme') == 'Fix Gimme login'
    # The project block the gateway prepends is never titled.
    assert title_generator.build_title_input('<project>\nGimme stuff\n</project>\n\nFix the login') == 'Fix the login'


def test_helper_default_follows_quota_when_a_route_is_out(monkeypatch):
    config = {'auxiliary': {'helper': {'provider': 'auto', 'model': ''}}}
    # OpenAI spent for the week; Claude Max fresh.
    quota = quota_snapshot(None, None, max_used=10, openai=100)
    chain = helper_model.candidates(config, quota, offered=OFFERED)
    assert chain[0] == ('claude-max', 'claude-haiku-5-5')
    assert chain[-1] == ('fork-openai', 'gpt-6-luna')
    # Claude Max out of its 5-hour window: the next seat leads, the spent one drops to the back.
    quota = quota_snapshot(None, 10, max_used=100, openai=50)
    assert helper_model.candidates(config, quota, offered=OFFERED)[0] == ('claude-1', 'claude-haiku-5-5')


def test_helper_falls_through_a_failing_route_and_gives_up_at_the_deadline(monkeypatch):
    calls = []

    def backend(route, model, config, messages, max_tokens):
        calls.append(route)
        if route == 'claude-max':
            raise RuntimeError('seat logged out')
        return 'ok'
    helper_model.set_backend(backend)
    monkeypatch.setattr(helper_model, '_catalog_models', lambda config, block=True: OFFERED)
    never = threading.Event()  # a route that never answers, released at teardown
    try:
        text, meta = helper_model.complete({}, [{'role': 'user', 'content': 'x'}], timeout=2)
        assert (text, meta['provider'], calls) == ('ok', 'claude-1', ['claude-max', 'claude-1'])
        helper_model.set_backend(lambda *a: never.wait(timeout=60) and 'late')
        with pytest.raises(helper_model.HelperUnavailable):
            helper_model.complete({}, [{'role': 'user', 'content': 'x'}], timeout=0.2)
    finally:
        never.set()
        helper_model.set_backend(None)


def test_a_slow_helper_route_is_hedged_by_the_next_one(monkeypatch):
    stuck = threading.Event()  # the first route hangs until teardown; only the hedge can answer

    def backend(route, model, config, messages, max_tokens):
        if route == 'claude-max':
            stuck.wait(timeout=60)
        return route
    helper_model.set_backend(backend)
    monkeypatch.setattr(helper_model, '_catalog_models', lambda config, block=True: OFFERED)
    monkeypatch.setattr(helper_model, 'HEDGE_AFTER_S', 0.1)
    try:
        text, meta = helper_model.complete({}, [{'role': 'user', 'content': 'x'}], timeout=10)
        assert text == meta['provider'] == 'claude-1'
    finally:
        stuck.set()
        helper_model.set_backend(None)


@pytest.mark.parametrize(('tier', 'route', 'expected'), [
    ('quick', 'claude-max', ('claude-sonnet-5-5', 'medium')),
    ('hard', 'claude-max', ('claude-opus-5-5', 'high')),
    ('frontier', 'claude-max', ('claude-fable-5-2', 'high')),
    ('frontier', 'claude-1', ('claude-opus-5-5', 'high')),  # no Fable on that seat: nearest lower tier
    ('quick', 'claude-2', ('claude-sonnet-5-5[1m]', 'medium')),  # the catalog's variant id
    ('visual', 'fork-openai', ('gpt-6.2-sol', 'medium')),   # no Terra offered: everyday
    ('quick', 'fork-openai', ('gpt-6.2-sol', 'low')),
])
def test_tiers_map_to_offered_models(tier, route, expected):
    offered = {'claude-max': ['claude-opus-5-5', 'claude-sonnet-5-5', 'claude-fable-5-2'],
               'claude-1': ['claude-opus-5-5', 'claude-sonnet-5-5'],
               'claude-2': ['claude-opus-5-5[1m]', 'claude-sonnet-5-5[1m]'],
               'fork-openai': ['gpt-6.2-sol', 'gpt-6.2-astra']}
    seat = (route, subscriptions.OPUS, 'medium') if route != 'fork-openai' else (route, subscriptions.SOL, 'high')
    choice = auto_route.pick_route(tier, seat, offered)
    assert (choice.model, choice.effort) == expected


@pytest.mark.parametrize(('tier', 'expected'), [
    ('hard', ('claude-opus-5-6', 'high')),
    ('quick', ('claude-sonnet-5-6[1m]', 'medium')),
])
def test_a_seat_offering_the_newest_release_routes_to_it(tier, expected):
    offered = {'claude-max': ['claude-opus-5-6', 'claude-sonnet-5-6[1m]', 'claude-opus-5-5', 'claude-sonnet-5-5']}
    choice = auto_route.pick_route(tier, ('claude-max', subscriptions.OPUS, 'medium'), offered)
    assert (choice.model, choice.effort) == expected


def test_unknown_catalog_or_tier_keeps_the_deterministic_pick():
    seat = ('claude-max', subscriptions.OPUS, 'medium')
    assert auto_route.pick_route('quick', seat, {}).tier is None
    assert auto_route.pick_route(None, seat, OFFERED).model == subscriptions.OPUS


def test_new_projects_need_evidence():
    repos, titles = ['Gimme', 'hermes-agent'], ['Leg day plan', 'Push day: workouts', 'Workouts deload week']
    assert auto_route.is_frequent('gimme', repos=repos, titles=titles)
    assert auto_route.canonical_name('gimme', repos) == 'Gimme'
    assert auto_route.is_frequent('Workouts', repos=repos, titles=titles)
    assert not auto_route.is_frequent('Volcanoes', repos=repos, titles=titles)


@pytest.mark.parametrize(('text', 'reason'), [
    ('/model claude-opus-5-5', 'command'), ('thanks!', 'acknowledgement'), ('go ahead', 'acknowledgement'),
    ('ship it', 'short'), ('fix that crash', ''), ('what changed?', ''),
])
def test_enhancer_skips_turns_it_cannot_improve(text, reason):
    assert prompt_enhancer.skip_reason(text) == reason
    assert prompt_enhancer.skip_reason('fix that crash', running=True) == 'steering'


def test_enhancer_guards_drop_rewrites_that_lose_references_or_balloon():
    original = 'rename `foo` in src/app.py to bar, keep tests at 100%'
    assert prompt_enhancer.acceptable(original, 'In src/app.py rename `foo` to bar and keep tests at 100% passing')
    assert not prompt_enhancer.acceptable(original, 'In the app file rename foo to bar and keep tests passing')
    assert not prompt_enhancer.acceptable('fix the login bug', 'fix the login bug ' + 'and more ' * 200)
    assert not prompt_enhancer.acceptable(original, original + '  ')


def test_a_route_out_of_quota_sits_out_later_calls(monkeypatch):
    calls = []

    def backend(route, model, config, messages, max_tokens):
        calls.append(route)
        if route == 'claude-max':
            raise RuntimeError("status 429: You've hit your weekly limit")
        return 'ok'
    helper_model.set_backend(backend)
    monkeypatch.setattr(helper_model, '_catalog_models', lambda config, block=True: OFFERED)
    monkeypatch.setattr(helper_model, '_benched', {})
    try:
        helper_model.complete({}, [{'role': 'user', 'content': 'x'}], timeout=2)
        helper_model.complete({}, [{'role': 'user', 'content': 'y'}], timeout=2)
        assert calls == ['claude-max', 'claude-1', 'claude-1']
    finally:
        helper_model.set_backend(None)


def test_a_new_project_must_be_named_in_the_message():
    assert auto_route.named_in('Gimme', 'Add this new feature to gimme')
    assert not auto_route.named_in('Gimme', 'make the onboarding screens feel more premium')
