"""``artifacts.list``: what threads made, from every thread the caller may read.

Threads deliver files in their transcripts: a ``MEDIA:`` line, a generated image, a page opened in the preview pane.
``index`` records the ones since its last pass in the artifact store (``hermes_cli/artifacts.py``), which copies them
out of the caches and scratch folders that get pruned. Its first pass covers every past thread. Housekeeping runs it
hourly, and a read runs it behind the answer.
"""
import asyncio
import json
import logging
from pathlib import Path
import re
import threading
import time

from pydantic import ValidationError

from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authorities import async_owner_scope, require_serving
from gateway.session_contract import SessionRef
from gateway.session_persistence import authority_persistence
from hermes_cli import artifacts
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.artifacts import ArtifactsListParams

logger = logging.getLogger(__name__)
_PAGE = 60
_INDEX_SECONDS = 10
_MEDIA = re.compile(r'^\s*[`"\']?MEDIA:\s*[`"\']?(.+?)[`"\']*\s*$', re.MULTILINE)
_FENCED = re.compile(r'^\s*(```+|~~~+).*?(?:^\s*\1|\Z)', re.MULTILINE | re.DOTALL)
_WIDGET = re.compile(r'^\s*::preview\{file="([^"\n]+)"', re.MULTILINE)
_indexing = threading.Lock()


def handlers(connection):
    return {'artifacts.list': lambda ref, params: _list(connection, params)}


async def _list(connection, params):
    actor, authority = connection.actor, connection.authority
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if not _PURPOSE_CAPABILITIES['interactive'] <= actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    try:
        request = ArtifactsListParams.model_validate(params, strict=True)
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    indexing = _refresh(authority)
    return {**await asyncio.to_thread(_page, authority, actor, request), 'indexing': indexing}


def _refresh(authority):
    """Index behind the read, at most every few seconds. Whether a pass is running."""
    state = authority.__dict__
    if state.get('_artifacts_task') is not None:
        return True
    if time.monotonic() - state.get('_artifacts_indexed', float('-inf')) < _INDEX_SECONDS:
        return False

    async def run():
        try:
            async with async_owner_scope(authority):
                await asyncio.to_thread(index, authority_persistence(authority))
        except Exception:  # health: allow BLE001 -- the page keeps what is recorded; the next read tries again
            logger.warning('Artifact index failed', exc_info=True)
        finally:
            state['_artifacts_indexed'] = time.monotonic()
            state['_artifacts_task'] = None

    state['_artifacts_task'] = asyncio.create_task(run())
    return True


def _readable(authority, actor, session_id):
    if 'session:operator' in actor.capabilities:
        return True
    try:
        authority.authorize(actor, SessionRef(authority.profile_id, session_id), 'session:read')
    except AuthorityRefusal as exc:
        if exc.reason not in {'permission_denied', 'not_found'}:
            raise
        return False
    return True


def _page(authority, actor, request):
    store = authority_persistence(authority)
    found = artifacts.everything(Path(store.scope.profile_dir))
    threads = list(dict.fromkeys(item.session_id for item in found))
    segments = store.lineage.current_segments(threads) if threads else {}
    # A deleted thread has no segment: its artifacts go with it.
    readable = {sid for sid in threads if sid in segments and _readable(authority, actor, sid)}
    found = [item for item in found if item.session_id in readable and request.session_id in (None, item.session_id)]
    titles = {}

    def thread(sid):
        if sid not in titles:
            session = store.sessions.get(segments[sid])
            titles[sid] = ((session.title if session else None) or '').strip() or 'Untitled'
        return titles[sid]

    query = (request.query or '').strip().casefold()
    if query:
        found = [item for item in found if query in item.title.casefold() or query in thread(item.session_id).casefold()]
    counts = {}
    for item in found:
        counts[item.kind] = counts.get(item.kind, 0) + 1
    if request.kind is not None:
        found = [item for item in found if item.kind == request.kind]
    start = 0
    if request.before is not None:
        start = next((at + 1 for at, item in enumerate(found) if item.id == request.before), len(found))
    page = found[start:start + _PAGE]
    return {'artifacts': [{'id': item.id, 'kind': item.kind, 'title': item.title, 'session_id': item.session_id,
                           'thread': thread(item.session_id), 'path': item.path, 'size': item.size,
                           'created_at': item.created_at} for item in page],
            'counts': counts, 'next': page[-1].id if start + _PAGE < len(found) else None}


# ── finding what threads delivered ────────────────────────────────────────


def index(store) -> int:
    """Record what this store's threads delivered since the last pass; how many messages were read."""
    from gateway.platforms.base import validate_media_delivery_path
    home = Path(store.scope.profile_dir)
    with _indexing:
        rows = list(store.messages.artifact_rows(after=artifacts.indexed_to(home)))
        for row in rows:
            for source, title in delivered(row):
                # The rule a delivery passes: no credentials, no env files, nothing outside what may be shared.
                path = source if artifacts.is_url(source) else validate_media_delivery_path(source)
                if path:
                    artifacts.record(home, session_id=_thread(store, row.session_id), source=path, title=title,
                                     created_at=row.at)
        if rows:
            artifacts.set_indexed_to(home, rows[-1].id)
    return len(rows)


def _thread(store, session_id):
    """The chat a message belongs to: its compressed segments are one thread, and a helper's work is its parent's."""
    chain = store.lineage.lineage(session_id)
    head = chain[0] if chain else session_id
    record = store.sessions.get(head)
    if record is not None and record.parent_session_id and record.source in {'tool', 'subagent'}:
        return store.lineage.conversation_root(head)
    return head


def delivered(row):
    """``(source, title)`` of what one message delivered; an empty title is taken from the file."""
    text = row.content or ''
    if row.role == 'tool':
        try:
            result = json.loads(text)
        except ValueError:
            return
        if isinstance(result, dict) and result.get('success') is True:
            source, title = result.get('image') or result.get('report'), result.get('prompt')
            if isinstance(source, str):
                yield source, title if isinstance(title, str) else ''
        return
    text = _FENCED.sub('', text)  # A quoted line is not a delivery.
    for match in (*_MEDIA.finditer(text), *_WIDGET.finditer(text)):
        yield match[1].strip(), ''
    for name, arguments in _calls(row.tool_calls):
        url = arguments.get('url')
        if name == 'desktop_preview' and isinstance(url, str):
            source = url.removeprefix('file://')
            if source.startswith('/') and artifacts.kind_of(source) == 'web_app':
                yield source, ''


def _calls(raw):
    """``(name, arguments)`` of the stored tool calls, the ones batched inside ``tool_call`` included."""
    try:
        calls = json.loads(raw) if raw else []
    except ValueError:
        return
    for call in calls if isinstance(calls, list) else []:
        function = call.get('function') if isinstance(call, dict) else None
        if not isinstance(function, dict):
            continue
        try:
            arguments = json.loads(function.get('arguments') or '{}')
        except (TypeError, ValueError):
            continue
        if not isinstance(arguments, dict):
            continue
        batch = arguments.get('calls') if function.get('name') == 'tool_call' else None
        if isinstance(batch, list):
            for inner in batch:
                if isinstance(inner, dict) and isinstance(inner.get('arguments'), dict):
                    yield inner.get('name'), inner['arguments']
        else:
            yield function.get('name'), arguments
