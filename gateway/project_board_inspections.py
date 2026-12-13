"""Profile-owned, stale-while-revalidate GitHub reads for the polling board."""
import asyncio
from collections import OrderedDict
import logging
from time import monotonic

from gateway.session_authorities import async_owner_scope
from hermes_cli import project_pull_request

logger = logging.getLogger(__name__)

TTL = 15
ERROR_BACKOFF = 60
_MAX_CONCURRENT = 4
_MAX_PENDING = 64
_MAX_CACHED = 256


class Inspections:
    """Accessed on the authority loop. Only the scoped inspection runs in a worker."""

    def __init__(self):
        self.results = OrderedDict()
        self.pending = {}
        self.slots = asyncio.Semaphore(_MAX_CONCURRENT)

    def observe(self, authority, key):
        cached = self.results.get(key)
        if cached is not None:
            self.results.move_to_end(key)
        if (cached is None or monotonic() >= cached[0]) and key not in self.pending and len(self.pending) < _MAX_PENDING:
            self.pending[key] = asyncio.create_task(self._inspect(authority, key))
        return cached[1] if cached is not None else None

    async def _inspect(self, authority, key):
        try:
            async with self.slots, async_owner_scope(authority):
                result = await asyncio.to_thread(project_pull_request.inspect, *key)
            ttl = TTL
        except Exception:
            # Detached from the caller. Scope setup and malformed remote responses also back off.
            logger.debug('Project pull request inspection failed', exc_info=True)
            result, ttl = (None, 'UNAVAILABLE'), ERROR_BACKOFF
        finally:
            self.pending.pop(key, None)
        self.results[key] = (monotonic() + ttl, result)
        self.results.move_to_end(key)
        if len(self.results) > _MAX_CACHED:
            self.results.popitem(last=False)


def observe(authority, link, base_branch):
    if not hasattr(authority, '_board_inspections'):
        authority._board_inspections = Inspections()
    return authority._board_inspections.observe(authority, (link['repo'], link['number'], base_branch))
