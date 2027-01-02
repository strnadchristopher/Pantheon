"""A silence marker is a note between agents and the runtime. No person ever reads one."""
from types import SimpleNamespace

import pytest

from gateway.response_filters import SilenceMarkerStreamHold, readable_reply, silence_allowed


@pytest.mark.parametrize('text', ['[SILENT]', '[Silent]', ' [SILENT]. ', 'NO_REPLY', '[SLIENT]'])
def test_a_bare_marker_is_nothing_to_read(text):
    assert readable_reply(text) == readable_reply(text, asked=False) == ''


def test_a_note_after_the_marker_is_read_only_by_someone_who_asked():
    note = '[SILENT] Noted: PR 225 is merged to main.'
    assert readable_reply(note, asked=False) == ''
    assert readable_reply(note) == 'Noted: PR 225 is merged to main.'
    assert readable_reply('All done.\n\n[SILENT]') == 'All done.'
    assert readable_reply('The [SILENT] marker is documented here.') == 'The [SILENT] marker is documented here.'


def test_the_main_agent_may_stay_silent_about_a_finished_request():
    assert silence_allowed('hidden', True)


def _stream(chunks, asked):
    hold = SilenceMarkerStreamHold(asked=asked)
    return ''.join([*(hold.feed(chunk) for chunk in chunks), hold.finish()])


def test_the_stream_never_types_a_marker():
    assert _stream(['[SIL', 'ENT]'], True) == ''
    assert _stream(['[SIL', 'ENT] Noted', ': merged.'], False) == ''
    assert _stream(['[SIL', 'ENT] Noted', ': merged.'], True) == 'Noted: merged.'
    assert _stream(['Silent ', 'retries ', 'work.'], True) == 'Silent retries work.'


def test_stored_markers_are_left_out_of_every_transcript():
    import tui_gateway.server as srv
    rows = srv._history_to_messages([
        {'role': 'user', 'content': 'agent note', 'display_kind': 'agent_message'},
        {'role': 'assistant', 'content': '[SILENT] Noted: merged.', 'reasoning': 'nothing to add'},
        {'role': 'user', 'content': 'Thanks!'},
        {'role': 'assistant', 'content': '[SILENT]'},
        {'role': 'assistant', 'content': 'Any time.'},
    ])
    assert [row['text'] for row in rows] == ['agent note', 'Thanks!', 'Any time.']


def test_a_silent_reply_to_an_agent_is_stored_hidden():
    from agent.session_persistence import _is_silent_machinery_reply
    for kind in ('hidden', 'agent_message', 'process_complete'):
        assert _is_silent_machinery_reply(SimpleNamespace(_turn_display_kind=kind),
                                          {'role': 'assistant', 'content': '[SILENT] nothing new'})


def test_a_plain_word_is_an_answer_to_someone_who_asked():
    from gateway.response_filters import readable_reply
    assert readable_reply('silent') == 'silent' and readable_reply('silent', asked=False) == ''
    assert readable_reply('SILENT') == readable_reply('[silent]') == ''
