"""Compute scheduler: the ``compute_queue`` tool. A plugin tool is deferred, so a thread that never queues work pays
for one catalog line. ``gateway/compute_watch.py`` drives the watcher."""

from .tool import NAME, SCHEMA, TOOLSET, compute_queue


def register(ctx):
    ctx.register_tool(name=NAME, toolset=TOOLSET, schema=SCHEMA, handler=compute_queue)
