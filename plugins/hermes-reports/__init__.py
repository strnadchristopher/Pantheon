"""Hermes Reports: the ``create-report`` tool. A plugin tool is deferred, so a thread that never asks for a report
pays for one catalog line, not the schema."""

from .report import NAME, SCHEMA, TOOLSET, create_report


def register(ctx):
    ctx.register_tool(name=NAME, toolset=TOOLSET, schema=SCHEMA, handler=create_report)
