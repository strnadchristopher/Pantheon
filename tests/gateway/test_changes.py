"""What's New: every entry in the repository reads, and the next update is what beta has and this build lacks."""
import json
from urllib.error import URLError

import pytest

from gateway import changes

ENTRY = '---\ntitle: {}\nkind: new\nwhere: iPhone\n---\nOne\nsentence.\n\nHow: Tap it.\n'


def test_every_entry_in_the_repository_reads():
    files = sorted(path.name for path in changes.ROOT.iterdir())
    assert sorted(entry['id'] + '.md' for entry in changes.installed()) == files


def test_an_entry_is_what_changed_and_how_to_use_it():
    assert changes.parse('2027-01-02-a-thing.md', ENTRY.format('A: thing')) == {
        'id': '2027-01-02-a-thing', 'day': '2027-01-02', 'title': 'A: thing', 'kind': 'new', 'where': 'iPhone',
        'what': 'One sentence.', 'how': 'Tap it.'}
    for name, text in (('notes.md', ENTRY), ('2027-01-02-a.md', 'no front matter'), ('2027-01-02-a.md', '---\ntitle: x\n---\ny')):
        assert changes.parse(name, text) is None


def test_the_next_update_is_read_once_and_survives_being_offline(monkeypatch):
    mine = changes.installed()[0]['id']
    asked = []

    def get(url, limit):
        asked.append(url)
        if url == changes._LISTING:
            return json.dumps([{'name': mine + '.md'}, {'name': 'README.md'}, {'name': '2099-01-01-next.md'}])
        return ENTRY.format('Next')
    monkeypatch.setattr(changes, '_get', get)
    held = {}
    assert [entry['title'] for entry in changes.read(held)['pending']] == ['Next']
    assert changes.read(held)['pending'] and len(asked) == 2

    def offline(url, limit):
        raise URLError('offline')
    monkeypatch.setattr(changes, '_get', offline)
    held['at'] -= changes._FRESH
    assert [entry['title'] for entry in changes.read(held)['pending']] == ['Next']
    assert held['pending'][0]['day'] == '2099-01-01' and changes.read(held)['pending'][0]['label'] == 'Thursday, January 1'
    assert changes.read({})['pending'] == [] and changes.read({})['changes']


@pytest.mark.parametrize('kind', changes.KINDS)
def test_the_history_has_every_kind(kind):
    assert any(entry['kind'] == kind for entry in changes.installed())
