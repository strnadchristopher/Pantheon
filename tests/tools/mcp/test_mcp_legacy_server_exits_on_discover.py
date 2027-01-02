"""An older server that exits on any request before ``initialize`` still connects (on the next attempt)."""
from __future__ import annotations

import asyncio

import pytest

from tools.mcp.connection import MCPServerTask


class _OldServer:
    """One process: the first request decides whether it lives."""

    def __init__(self):
        self.closed = False

    async def discover(self):
        self.closed = True
        raise ConnectionError("Connection closed")

    async def initialize(self):
        if self.closed:
            raise ConnectionError("Connection closed")
        return "initialized"


def test_the_next_attempt_opens_with_initialize():
    async def run():
        server = MCPServerTask("old")
        with pytest.raises(ConnectionError):
            await server._negotiate_session(_OldServer(), 1.0)
        return await server._negotiate_session(_OldServer(), 1.0)

    assert asyncio.run(run()) == "initialized"
