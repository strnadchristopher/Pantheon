"""The artifact store: one durable record per thing a thread made (an image, a web app, a report, another file).

Rows live in the profile's ``projects.db``. A local file is copied under ``<home>/artifacts/threads/<id>/``, so the
record still opens after the scratch or cache file it came from was pruned. ``gateway/artifacts.py`` finds what threads
delivered, the pages of the ``create-report`` tool (``plugins/hermes-reports``) included.
"""
from __future__ import annotations

import base64
from dataclasses import dataclass
import hashlib
from html import unescape
import mimetypes
import os
from pathlib import Path
import re
import shutil
from typing import Literal
from urllib.parse import unquote, urlsplit

from hermes_cli import projects_db
from hermes_cli.sqlite_util import write_txn

Kind = Literal['image', 'web_app', 'report', 'file']
IMAGES = frozenset({'.png', '.jpg', '.jpeg', '.gif', '.webp', '.svg', '.bmp', '.avif'})
PAGES = frozenset({'.html', '.htm'})
TITLE_CHARS = 120
# A larger file is listed where it is instead of being copied.
COPY_BYTES = 1024 ** 3
# What a page may bring along. Written into it as base64 this stays under what the gateway sends in one read (16 MB).
_ASSET_BYTES = 10 * 1024 ** 2


@dataclass(frozen=True)
class Artifact:
    id: str
    session_id: str
    kind: Kind
    title: str
    path: str
    size: int | None
    created_at: float


def root(home: Path) -> Path:
    return home / 'artifacts'


def reports(home: Path) -> Path:
    """Where ``create-report`` writes its pages; a page delivered from here is a report."""
    return root(home) / 'reports'


def is_url(source: str) -> bool:
    return source.startswith(('https://', 'http://'))


def kind_of(source: str) -> Kind:
    suffix = Path(urlsplit(source).path if is_url(source) else source).suffix.lower()
    return 'image' if suffix in IMAGES else 'web_app' if suffix in PAGES else 'file'


def _database(home: Path):
    return projects_db.connect_closing(home / 'projects.db')


def _artifact(row) -> Artifact:
    return Artifact(row['id'], row['session_id'], row['kind'], row['title'], row['path'], row['size'], row['created_at'])


def everything(home: Path) -> list[Artifact]:
    """Every record, newest first."""
    with _database(home) as db:
        return [_artifact(row) for row in db.execute('SELECT * FROM artifacts ORDER BY created_at DESC, id DESC')]


def record(home: Path, *, session_id: str, source: str, created_at: float, title: str = '') -> Artifact | None:
    """Keep *source* (an absolute path the caller cleared, or a URL) as *session_id*'s artifact.

    One record per thread and source: delivering a file again keeps the record, and a file that changed since
    replaces the copy and moves to its new time. None when the file is gone.
    """
    artifact_id = hashlib.sha256(f'{session_id}\0{source}'.encode()).hexdigest()[:16]
    with _database(home) as db:
        known = db.execute('SELECT * FROM artifacts WHERE id=? OR (session_id=? AND path=?)',
                           (artifact_id, session_id, source)).fetchone()
    size, path, changed = None, source, False
    if not is_url(source):
        try:
            size = os.stat(source).st_size
            path, changed = _keep_file(home, artifact_id, Path(source))
        except FileNotFoundError:
            return _artifact(known) if known else None
    if known and not changed:
        return _artifact(known)
    if known:
        title, artifact_id = known['title'], known['id']
    kind = 'report' if Path(source).is_relative_to(reports(home)) else kind_of(source)
    row = Artifact(artifact_id, session_id, kind, _title(title, source), path, size, created_at)
    with _database(home) as db, write_txn(db):
        db.execute('INSERT INTO artifacts(id,session_id,kind,title,path,size,created_at) VALUES(?,?,?,?,?,?,?) '
                   'ON CONFLICT(id) DO UPDATE SET path=excluded.path, size=excluded.size, created_at=excluded.created_at',
                   (row.id, row.session_id, row.kind, row.title, row.path, row.size, row.created_at))
    return row


def _keep_file(home: Path, artifact_id: str, source: Path) -> tuple[str, bool]:
    """``(the path that lasts, whether its bytes are new)``."""
    if source.is_relative_to(root(home)):
        return str(source), False
    stat = source.stat()
    if stat.st_size > COPY_BYTES:
        return str(source), False
    kept = root(home) / 'threads' / artifact_id / source.name
    # The copy carries its source's time, which is how a changed source is told from the same one.
    if kept.exists() and kept.stat().st_mtime_ns == stat.st_mtime_ns:
        return str(kept), False
    kept.parent.mkdir(parents=True, exist_ok=True)
    partial = kept.with_name(f'.{kept.name}.partial')
    try:
        if source.suffix.lower() in PAGES:
            partial.write_text(_self_contained(source), encoding='utf-8')
            shutil.copystat(source, partial)
        else:
            shutil.copy2(source, partial)
        os.replace(partial, kept)
    finally:
        partial.unlink(missing_ok=True)
    return str(kept), True


def data_uri(path: Path) -> str:
    kind = mimetypes.guess_type(path.name)[0] or 'application/octet-stream'
    return f'data:{kind};base64,{base64.b64encode(path.read_bytes()).decode("ascii")}'


_LOADING_TAG = re.compile(r'<(?:img|script|source|video|audio|link)\b[^>]*>', re.IGNORECASE)
_LINK = re.compile(r'(\b(?:src|href|poster)\s*=\s*)(["\'])(.*?)\2', re.IGNORECASE)
_PAGE_TITLE = re.compile(r'<title[^>]*>(.*?)</title>', re.IGNORECASE | re.DOTALL)


def _self_contained(page: Path) -> str:
    """The page with the pictures, scripts and styles beside it written into it, so one file is all of it.
    A link that leaves its folder or names a dotfile stays a link."""
    folder, budget = page.parent.resolve(), _ASSET_BYTES

    def written_in(match):
        nonlocal budget
        parts = urlsplit(unescape(match[3]))
        if parts.scheme or parts.netloc or not parts.path or parts.path.startswith('/'):
            return match[0]
        asset = (folder / unquote(parts.path)).resolve()
        if not asset.is_relative_to(folder) or not asset.is_file():
            return match[0]
        size = asset.stat().st_size
        if size > budget or any(part.startswith('.') for part in asset.relative_to(folder).parts):
            return match[0]
        budget -= size
        return f'{match[1]}{match[2]}{data_uri(asset)}{match[2]}'

    text = page.read_text(encoding='utf-8-sig', errors='replace')
    return _LOADING_TAG.sub(lambda tag: _LINK.sub(written_in, tag[0]), text)


def _title(title: str, source: str) -> str:
    title = ' '.join(title.split())
    if not title and not is_url(source) and Path(source).suffix.lower() in PAGES:
        found = _PAGE_TITLE.search(Path(source).read_text(encoding='utf-8-sig', errors='replace'))
        title = ' '.join(unescape(found[1]).split()) if found else ''
    if not title:
        name = Path(unquote(urlsplit(source).path) if is_url(source) else source)
        title = re.sub(r'[-_\s]+', ' ', name.stem).strip() or name.name or source
        title = title[:1].upper() + title[1:]
    return title if len(title) <= TITLE_CHARS else title[:TITLE_CHARS - 1].rstrip() + '…'


def indexed_to(home: Path) -> int:
    """The last message row whose deliveries were recorded."""
    with _database(home) as db:
        row = db.execute("SELECT value FROM project_meta WHERE key='artifacts_indexed_to'").fetchone()
    return int(row['value']) if row else 0


def set_indexed_to(home: Path, message_id: int) -> None:
    with _database(home) as db, write_txn(db):
        db.execute("INSERT INTO project_meta(key,value) VALUES('artifacts_indexed_to',?) "
                   'ON CONFLICT(key) DO UPDATE SET value=excluded.value', (str(message_id),))
