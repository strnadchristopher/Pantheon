"""The desktop sidebar's list (``session.list`` stored scope with ``picker: true``) is the whole chat list.

The GPUI client never merges the live feed, and a canonical chat stays open (not closed) after its
viewer detaches without ``end_reason``. Without ``include_open`` a chat open in another window, or in
this one, or just left by a plain detach, was missing from the sidebar (round 5 integration, 23:30).
A plain stored listing (the TUI's resumable history, beside its own live feed) is unchanged.
"""
import pytest
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_tui_detach_end_stamp import _call, _native, _owner


async def _chat(db, authority, viewer, tmp_path, request_id):
    from gateway.session_local import create_local_session
    sid = create_local_session(authority, viewer.actor, {
        'request_id': request_id, 'source': 'gui', 'cwd': str(tmp_path), 'model': 'm', 'toolsets': []}).session_id
    seed_messages(db, sid, {'role': 'user', 'content': f'question {request_id}'}, {'role': 'assistant', 'content': 'a'})
    return sid


def _ids(page):
    return [row['id'] for row in page['sessions']]


PICKER = {'scope': 'stored', 'picker': True, 'chats_only': True}


@pytest.mark.asyncio
async def test_a_chat_open_in_another_client_is_in_the_picker_list(tmp_path, monkeypatch):
    db, authority = await _owner(tmp_path, monkeypatch)
    holder, lister = _native(authority, tmp_path), _native(authority, tmp_path)
    sid = await _chat(db, authority, holder, tmp_path, 'r1')
    await _call(holder, 'session.resume', session_id=sid)  # another window has it open

    listed = await _call(lister, 'session.list', **PICKER)
    assert _ids(listed) == [sid]
    row = listed['sessions'][0]
    assert (row['session_id'], row['running'], row['title'] is not None) == (sid, False, True)
    assert 'last_active_at' in row  # the picker fields the sidebar sorts and labels by
    # The TUI's resumable history (no picker flag) still leaves an open chat to its live feed.
    assert _ids(await _call(lister, 'session.list', scope='stored')) == []
    assert sid in _ids(await _call(lister, 'session.list'))


@pytest.mark.asyncio
async def test_a_chat_left_by_a_plain_detach_and_this_clients_own_open_chat_stay_listed(tmp_path, monkeypatch):
    db, authority = await _owner(tmp_path, monkeypatch)
    viewer = _native(authority, tmp_path)
    left = await _chat(db, authority, viewer, tmp_path, 'r1')
    resumed = await _call(viewer, 'session.resume', session_id=left)
    await _call(viewer, 'session.detach', session_id=left, subscription_id=resumed['subscription_id'])
    held = await _chat(db, authority, viewer, tmp_path, 'r2')
    await _call(viewer, 'session.resume', session_id=held)

    assert set(_ids(await _call(viewer, 'session.list', **PICKER))) == {left, held}


@pytest.mark.asyncio
async def test_another_principals_open_chat_is_never_listed(tmp_path, monkeypatch):
    from gateway.session_controls import AuthorityConnection
    from types import SimpleNamespace
    db, authority = await _owner(tmp_path, monkeypatch)
    owner = _native(authority, tmp_path)
    sid = await _chat(db, authority, owner, tmp_path, 'r1')
    await _call(owner, 'session.resume', session_id=sid)
    stranger = AuthorityConnection(authority, SimpleNamespace(write=lambda frame: None), {
        'provider': 'local', 'user_id': 'someone-else', 'profile_id': str(tmp_path), 'instance_id': 'owner'})
    reply = await stranger.dispatch({'id': 1, 'method': 'session.list', 'params': PICKER})
    assert 'error' in reply or sid not in _ids(reply['result'])
