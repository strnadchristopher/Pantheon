"""The ask ledger: what may wait on the person, and how it stops waiting."""
from types import SimpleNamespace

import pytest

from gateway import asks
from persistence.core.errors import AuthorityRefusal


class _Meta(dict):
    def set(self, key, value):
        self[key] = value

    def replace(self, key, expected, value):
        if self.get(key) != expected:
            return False
        self[key] = value
        return True


@pytest.fixture
def store():
    return SimpleNamespace(state_meta=_Meta())


def _ask(store, **changes):
    return asks.create(store, **{**dict(
        session_id='thread', seq=4, kind='question', text='Ship it to the App Store now?',
        why='Publishing is his call.', level='manager', now=100.), **changes})


def test_only_a_specific_ask_is_recorded(store):
    for bad in ({'text': 'Finished, ready for review.'}, {'why': ''}, {'text': ''}, {'kind': 'review'},
                {'kind': 'task', 'text': 'Run sudo ./install.sh', 'why': ' '}, {'choices': ['Only one']}):
        with pytest.raises(AuthorityRefusal):
            _ask(store, **bad)
    assert asks.listed(store) == []


def test_an_ask_reaches_the_person_only_by_climbing(store):
    ask = _ask(store)
    assert asks.listed(store, 'person') == []
    asks.climb(store, ask['id'], 'main', now=110.)
    assert asks.listed(store, 'person') == []
    asks.climb(store, ask['id'], 'person', 'Ready to go. Want me to ship it?', now=120.)
    [held] = asks.listed(store, 'person')
    assert (held['message'], held['text']) == ('Ready to go. Want me to ship it?', ask['text'])
    # A late manager decision cannot pull it back down.
    assert asks.climb(store, ask['id'], 'main', now=130.)['level'] == 'person'


def test_an_unhandled_ask_climbs_instead_of_being_dropped(store):
    ask = _ask(store)
    assert asks.overdue(store, now=100. + asks.HOLD - 1) == []
    assert [item['id'] for item in asks.overdue(store, now=100. + asks.HOLD)] == [ask['id']]
    asks.climb(store, ask['id'], asks.above('manager'), now=2000.)
    assert asks.overdue(store, now=2001.) == []


def test_an_ask_nobody_worded_never_reaches_the_person(store):
    ask = _ask(store, kind='task', text='Something is missing here.', worded=False)
    asks.climb(store, ask['id'], 'main', now=200.)
    assert asks.climb(store, ask['id'], 'person', now=9999.)['level'] == 'main'
    said = asks.climb(store, ask['id'], 'person', 'Sign in to the mail account in Chrome on Noah.', now=9999.)
    assert (said['level'], said['message']) == ('person', 'Sign in to the mail account in Chrome on Noah.')


def test_repeating_an_ask_keeps_its_level_and_a_new_one_replaces_it(store):
    first = _ask(store)
    asks.climb(store, first['id'], 'person')
    assert _ask(store, seq=6)['id'] == first['id']
    second = _ask(store, seq=6, text='Which signing team?', choices=['Personal', 'Maple'])
    assert [ask['id'] for ask in asks.listed(store)] == [second['id']]
    assert asks.answer(store, first['id'], choice='yes')[0] == 'expired'


def test_an_answer_counts_once(store):
    ask = _ask(store)
    with pytest.raises(AuthorityRefusal):
        asks.answer(store, ask['id'], choice='maybe')
    with pytest.raises(AuthorityRefusal):
        asks.answer(store, ask['id'])
    outcome, held = asks.answer(store, ask['id'], choice='yes')
    assert (outcome, held['answer']) == ('accepted', 'Yes')
    outcome, held = asks.answer(store, ask['id'], text='No, wait')
    assert (outcome, held['answer']) == ('already_answered', 'Yes')
    assert asks.open_for(store, 'thread') is None


def test_a_task_done_outside_the_thread_clears(store):
    """The Archie login installer: the person ran it and never replied in the chat."""
    ask = _ask(store, kind='task', text='Run sudo ./install.sh on Archie', why='It needs his password.')
    asks.climb(store, ask['id'], 'person')
    [ended] = asks.clear(store, ask_id=ask['id'], reason='The installed files are newer than the request.')
    assert ended['state'] == 'cleared'
    assert asks.listed(store) == []
    assert asks.answer(store, ask['id'], text='Done')[0] == 'expired'


def test_a_settled_ask_is_not_reopened_by_reading_its_turn_again(store):
    ask = _ask(store)
    asks.clear(store, ask_id=ask['id'], reason='done elsewhere')
    assert _ask(store)['state'] == 'cleared'
    assert asks.listed(store) == []


def test_new_input_clears_older_asks_only(store):
    _ask(store, seq=4)
    assert asks.clear(store, session_id='thread', before_seq=4) == []
    assert len(asks.clear(store, session_id='thread', before_seq=5)) == 1


@pytest.mark.parametrize('asked, reworded, offered', [
    ('May I restart the server?', '', ['Yes', 'No']),
    ('Ship it now?', '', ['Yes', 'No']),
    ('Which branch should I use?', '', []),
    ('Should I use red or blue?', '', []),
    ('May I restart the server?', 'When may Sam restart the server?', []),
    ('When may I restart the server?', 'May Sam restart the server now?', ['Yes', 'No']),
])
def test_yes_and_no_are_offered_only_when_they_answer_the_question(store, asked, reworded, offered):
    from gateway.session_home_attention import person_ask
    ask = asks.create(store, session_id='s', seq=1, kind='question', text=asked, why='It is live.', level='main')
    ask = asks.climb(store, ask['id'], 'person', reworded)
    assert [choice['label'] for choice in ask['choices']] == offered
    _, prompt = person_ask(ask)
    assert [choice['label'] for choice in prompt['choices']] == offered and prompt['free_text']
