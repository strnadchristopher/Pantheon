"""A title an agent types is cut to the rule and never replaces one the person typed."""
import pytest

from persistence.sqlite._holder import StoreHolder
from persistence.sqlite.conversation._store.sessions import create_session, get_session
from persistence.sqlite.conversation._store.titles import set_auto_title, set_session_title
from session_rules.titles import TITLE_CHARS, TITLE_WORDS, short_title


@pytest.mark.parametrize('typed', [
    'SEND ALWAYS: composer accepts a message in every state (GPUI)',
    'RELEASE 1.1.0: promote beta to main, publish and verify Pantheon 1.1.0',
    'Investigate the reason that sidebar rows keep jumping around',
])
def test_a_long_agent_title_is_cut_to_the_rule(typed):
    title = short_title(typed)
    assert 1 < len(title.split()) <= TITLE_WORDS and len(title) <= TITLE_CHARS
    assert title != typed and ':' not in title


@pytest.mark.parametrize('title', ['Send never blocked', 'Threads open instantly', 'Fix login', 'API'])
def test_a_title_that_follows_the_rule_is_kept(title):
    assert short_title(title) == title


def test_an_agent_title_outranks_the_generator_and_never_the_person(tmp_path):
    db = StoreHolder(db_path=tmp_path / 'state.db')
    try:
        create_session(db, 's', 'desktop')
        assert set_auto_title(db, 's', 'Generated', source='llm')
        assert set_auto_title(db, 's', 'Agent one', source='agent')
        assert not set_auto_title(db, 's', 'Generated again', source='llm')
        assert set_auto_title(db, 's', 'Agent two', source='agent')
        assert set_session_title(db, 's', 'His own')
        assert not set_auto_title(db, 's', 'Agent three', source='agent')
        assert get_session(db, 's')['title'] == 'His own'
    finally:
        db.close()
