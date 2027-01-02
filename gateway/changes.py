"""``changes.list``: what is new in Pantheon, in the person's words (``changes`` in ``gateway.ready`` ``features``).

Every pull request a person would notice adds ``changes/YYYY-MM-DD-slug.md``: a title, a kind (new, better or fix),
where it shows, one or two sentences on what they have now, and ``How:`` for something they can try. The
installed build carries its own files, so its history needs no network. What the next update would bring is the
files the beta branch has and this build lacks, read from the public repository at most once every ``_FRESH`` seconds.
"""
import asyncio
import json
import logging
import re
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import date, datetime
from pathlib import Path
from urllib.error import URLError
from urllib.request import Request, urlopen

from hermes_time import get_timezone
from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)
ROOT = Path(__file__).resolve().parents[1] / 'changes'
KINDS = ('new', 'better', 'fix')
_NAME = re.compile(r'(\d{4}-\d{2}-\d{2})-[a-z0-9][a-z0-9-]*\.md')
_LISTING = 'https://api.github.com/repos/strnadchristopher/Pantheon/contents/changes?ref=beta'
_RAW = 'https://raw.githubusercontent.com/strnadchristopher/Pantheon/beta/changes/'
_FRESH = 15 * 60
_PENDING_MAX = 60
_ENTRY_BYTES = 16 * 1024


def parse(name, text):
    """The entry a file holds, or None when it is not one."""
    named = _NAME.fullmatch(name)
    _, fence, rest = text.partition('---\n')
    head, closed, body = rest.partition('\n---\n')
    fields = dict(line.split(':', 1) for line in head.splitlines() if ':' in line)
    fields = {key.strip(): value.strip() for key, value in fields.items()}
    if not (named and fence and closed and fields.get('title') and fields.get('kind') in KINDS and body.strip()):
        return None
    what, _, how = body.partition('\nHow:')
    return {'id': name.removesuffix('.md'), 'day': named[1], 'title': fields['title'], 'kind': fields['kind'],
            'where': fields.get('where') or 'Everywhere', 'what': ' '.join(what.split()), 'how': ' '.join(how.split())}


def _ordered(entries):
    """Newest day first; inside one, new things, then better ones, then fixes."""
    entries = sorted(filter(None, entries), key=lambda entry: (KINDS.index(entry['kind']), entry['title']))
    return sorted(entries, key=lambda entry: entry['day'], reverse=True)


def installed(root=None):
    return _ordered(parse(path.name, path.read_text(encoding='utf-8')) for path in (root or ROOT).glob('*.md'))


def _get(url, limit):
    with urlopen(Request(url, headers={'User-Agent': 'Pantheon'}), timeout=10) as reply:
        return reply.read(limit).decode('utf-8')


def _pending(have):
    names = [item['name'] for item in json.loads(_get(_LISTING, 4 * 1024 * 1024)) if _NAME.fullmatch(item.get('name', ''))]
    missing = sorted((name for name in names if name.removesuffix('.md') not in have), reverse=True)[:_PENDING_MAX]
    with ThreadPoolExecutor(8) as pool:
        return _ordered(pool.map(lambda name: parse(name, _get(_RAW + name, _ENTRY_BYTES)), missing))


def _labeled(entries):
    from gateway.daily_results import day_label
    today = datetime.now(get_timezone()).date()
    return [{**entry, 'label': day_label(date.fromisoformat(entry['day']), today)} for entry in entries]


def read(held):
    """``{changes, pending}``. *held* keeps the last answer about the next update across calls."""
    have = installed()
    if time.monotonic() - held.get('at', float('-inf')) >= _FRESH:
        held['at'] = time.monotonic()
        try:
            held['pending'] = _pending({entry['id'] for entry in have})
        except (URLError, OSError, ValueError):
            logger.info('the next update\'s changes could not be read', exc_info=True)
    return {'changes': _labeled(have), 'pending': _labeled(held.get('pending', []))}


async def _list(connection, ref, params):
    from gateway.session_home_attention import _authorize
    if set(params) - {'profile'}:
        raise AuthorityRefusal('invalid_params')
    authority, _ = _authorize(connection)
    lock = authority.__dict__.setdefault('_changes_lock', asyncio.Lock())
    async with lock:
        return await asyncio.to_thread(read, authority.__dict__.setdefault('_changes_held', {}))


def handlers(connection):
    from functools import partial
    return {'changes.list': partial(_list, connection)}
