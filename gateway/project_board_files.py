"""Files a project board task carries to its chat.

A To Do card has no chat yet, so its files wait beside the profile's ``projects.db``. Starting the task
stages them for the chat the way a session composer does: images, audio and video as native
attachments, any other file as an ``@file:`` reference. Deleting or dismissing the card removes them.
"""
import asyncio
import base64
import binascii
import json
import re
from pathlib import Path
import uuid

from gateway.owner_identity import same_owner
from gateway.session_persistence import authority_persistence
from hermes_cli import project_board as board
from hermes_cli.sqlite_util import write_txn
from persistence.core.errors import AuthorityRefusal

LIMIT = 8
_IMAGES = frozenset({'.png', '.jpg', '.jpeg', '.gif', '.webp'})
# The session composer's own caps: image.attach_bytes, media.attach_bytes, and a desktop file.
_CAPS = {'image': 25 * 1024 * 1024, 'media': 64 * 1024 * 1024, 'file': 64 * 1024 * 1024}


def directory(authority):
    return Path(authority_persistence(authority).scope.profile_dir) / 'project_board' / 'attachments'


def kind_of(name):
    from gateway.session_images import _MEDIA_MIMES
    suffix = Path(name).suffix.lower()
    return 'image' if suffix in _IMAGES else 'media' if suffix in _MEDIA_MIMES else 'file'


def _clean(name):
    # A bare file name: no directories, no control characters.
    cleaned = re.sub(r'[\x00-\x1f/\\]+', '_', Path(str(name or '').strip()).name).strip(' .')
    return (cleaned or 'attachment')[:200]


def _decode(content, cap):
    # Refuse an oversized payload before decoding it.
    if not content or len(content) > (cap // 3 + 1) * 4:
        raise AuthorityRefusal('invalid_params', field='content_base64', detail='The file is empty or too large')
    try:
        data = base64.b64decode(content, validate=True)
    except (binascii.Error, ValueError) as exc:
        raise AuthorityRefusal('invalid_params', field='content_base64') from exc
    if not data or len(data) > cap:
        raise AuthorityRefusal('invalid_params', field='content_base64', detail='The file is empty or too large')
    return data


def _editable(db, actor, pid, cid):
    board.settings(db, pid)
    row = board.get(db, pid, cid)
    if not same_owner(row['owner'], actor.subject) and 'session:operator' not in actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    if row['status'] != 'todo' or row['dismissed_at'] is not None:
        raise AuthorityRefusal('invalid_params', detail='Only To Do items take attachments')
    return row


def attach(authority, actor, pid, cid, name, content):
    """Keep one file on a To Do card. Returns the card."""
    from gateway.project_board_sessions import database
    name = _clean(name)
    kind = kind_of(name)
    data = _decode(content, _CAPS[kind])
    with database(authority) as db:
        if len(board.attachments(_editable(db, actor, pid, cid))) >= LIMIT:
            raise AuthorityRefusal('invalid_params', detail=f'Attach up to {LIMIT} files')
    root = directory(authority)
    root.mkdir(parents=True, exist_ok=True)
    file_id = uuid.uuid4().hex
    stored = file_id + Path(name).suffix.lower()
    item = dict(id=file_id, name=name, kind=kind, size=len(data), file=stored)
    target = root / stored
    with target.open('xb') as out:
        out.write(data)
    try:
        with database(authority) as db, write_txn(db):
            row = _editable(db, actor, pid, cid)
            items = board.attachments(row)
            if len(items) >= LIMIT:
                raise AuthorityRefusal('invalid_params', detail=f'Attach up to {LIMIT} files')
            return board.card(board.update(db, row, attachments=json.dumps([*items, item])))
    except BaseException:
        target.unlink(missing_ok=True)
        raise


def detach(authority, actor, pid, cid, attachment_id):
    """Take a file off a To Do card. One already gone is not an error. Returns the card."""
    from gateway.project_board_sessions import database
    with database(authority) as db, write_txn(db):
        row = _editable(db, actor, pid, cid)
        items = board.attachments(row)
        kept = [item for item in items if item['id'] != attachment_id]
        if len(kept) == len(items):
            return board.card(row)
        row = board.update(db, row, attachments=json.dumps(kept) if kept else None)
    discard([item for item in items if item['id'] == attachment_id], authority)
    return board.card(row)


def discard(items, authority):
    root = directory(authority)
    for item in items:
        (root / Path(item['file']).name).unlink(missing_ok=True)


async def stage_for_task(authority, session_id, row):
    """Stage a starting task's files for its chat: ``(file references, native attachments)``."""
    items = board.attachments(row)
    if not items:
        return [], []
    from gateway.session_ancillary import stage_session_file
    from gateway.session_images import _stage, _stage_media
    from hermes_constants import get_hermes_dir
    images = get_hermes_dir('cache/images', 'image_cache', home=Path(authority.profile_id))
    root = directory(authority)
    references, attachments = [], []
    for item in items:
        try:
            data = await asyncio.to_thread((root / Path(item['file']).name).read_bytes)
        except OSError as exc:
            raise AuthorityRefusal('invalid_params', detail=f'{item["name"]} is missing. Remove it and start again.') from exc
        content = base64.b64encode(data).decode('ascii')
        if item['kind'] == 'file':
            staged = await stage_session_file(authority, session_id, {
                'data_url': f'data:application/octet-stream;base64,{content}', 'name': item['name']})
            references.append(staged['ref_text'])
            continue
        stage = _stage if item['kind'] == 'image' else _stage_media
        try:
            staged = await asyncio.to_thread(stage, images, {'content_base64': content, 'filename': item['name']})
        except AuthorityRefusal as exc:
            raise AuthorityRefusal(exc.reason, detail=f'{item["name"]} could not be attached') from exc
        attachments.append({'path': staged['path'], 'mime': staged['mime']})
    return references, attachments
