"""Prevent raw status comparisons in the owners of converted lifecycles."""

from __future__ import annotations

import ast
from collections.abc import Iterator
from itertools import pairwise


def _status_field(node: ast.expr, fields: frozenset[str]) -> bool:
    if isinstance(node, ast.Name):
        return node.id in fields
    if isinstance(node, ast.Attribute):
        return node.attr in fields
    if isinstance(node, ast.Subscript):
        return isinstance(node.slice, ast.Constant) and node.slice.value in fields
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute) and node.func.attr == "get":
        return bool(node.args and isinstance(node.args[0], ast.Constant) and node.args[0].value in fields)
    return False


def _raw_status(node: ast.expr, values: frozenset[str]) -> bool:
    if isinstance(node, ast.Constant):
        return isinstance(node.value, str) and node.value in values
    if isinstance(node, (ast.List, ast.Set, ast.Tuple)):
        return any(_raw_status(item, values) for item in node.elts)
    return False


def _compares_raw_status(tree: ast.Module, fields: frozenset[str], values: frozenset[str]) -> Iterator[int]:
    for node in ast.walk(tree):
        if isinstance(node, ast.Compare):
            operands = (node.left, *node.comparators)
            for left, right in pairwise(operands):
                if (_status_field(left, fields) and _raw_status(right, values)
                        or _raw_status(left, values) and _status_field(right, fields)):
                    yield node.lineno
                    break


def approval_wait_status(tree: ast.Module, ctx) -> Iterator[int]:
    return _compares_raw_status(tree, frozenset({"state"}), frozenset({
        "set", "interrupted", "timeout", "notify_failed",
    }))


def cron_execution_status(tree: ast.Module, ctx) -> Iterator[int]:
    return _compares_raw_status(tree, frozenset({"status"}), frozenset({
        "claimed", "running", "unknown", "failed", "completed", "cancelled", "missed",
    }))


def producer_turn_status(tree: ast.Module, ctx) -> Iterator[int]:
    return _compares_raw_status(tree, frozenset({"phase"}), frozenset({
        "executing", "awaiting_delivery", "closed",
    }))


def process_publication_status(tree: ast.Module, ctx) -> Iterator[int]:
    return _compares_raw_status(tree, frozenset({"_publication"}), frozenset({
        "unclaimed", "publishing", "published",
    }))


def admission_status(tree: ast.Module, ctx) -> Iterator[int]:
    return _compares_raw_status(tree, frozenset({"status"}), frozenset({
        "queued", "started", "unknown", "terminal",
    }))
