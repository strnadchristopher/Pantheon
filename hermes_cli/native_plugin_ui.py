"""Small data-only native UI SDK for Python agent plugins (protocol version 1)."""
from __future__ import annotations

import json
from typing import Any, Literal, NotRequired, TypedDict


class Action(TypedDict):
    name: str
    value: Any


class Node(TypedDict):
    key: str
    kind: Any
    text: str
    children: list[Node]
    action: Action | None
    icon: NotRequired[str]


class View(TypedDict):
    surface: str
    resource: str
    session: str | None
    data: Any
    local: dict[str, Any]
    saved: dict[str, Any]


class Effect(TypedDict):
    kind: Literal['local', 'save', 'data', 'send', 'open', 'external', 'request']
    key: NotRequired[str]
    value: NotRequired[Any]
    text: NotRequired[str]
    force: NotRequired[bool]
    surface: NotRequired[str]
    resource: NotRequired[str]
    url: NotRequired[str]
    slot: NotRequired[str]
    verb: NotRequired[str]
    path: NotRequired[str]
    body: NotRequired[Any]


def node(key: str, kind: Any = 'Text', text: str = '', *, children: list[Node] | None = None,
         action: Action | None = None, icon: str | None = None) -> Node:
    result: Node = {'key': key, 'kind': kind, 'text': text, 'children': children or [], 'action': action}
    if icon is not None:
        result['icon'] = icon
    return result


def column(key: str, *children: Node) -> Node:
    return node(key, 'Column', children=list(children))


def text(key: str, value: str) -> Node:
    return node(key, text=value)


def json_view(key: str, value: Any) -> Node:
    """Bounded structured inspection, complete Copy, and scroll isolation in the host."""
    return node(key, 'Json', json.dumps(value, ensure_ascii=False, allow_nan=False))


def heading(key: str, value: str) -> Node:
    return node(key, 'Heading', value)


def button(key: str, label: str, name: str, value: Any = None, *,
           optimistic: dict[str, Any] | None = None, patches: dict[str, dict] | None = None,
           icon: str | None = None) -> Node:
    # The reserved fields are data interpreted by the host in the same frame.
    return node(key, 'Button', label, icon=icon, action={'name': name, 'value': {
        'payload': value, '_local': optimistic or {}, '_patches': patches or {}}})


def check(key: str, label: str, checked: bool, name: str, *, optimistic: dict[str, Any] | None = None) -> Node:
    return node(key, {'Check': checked}, label, action={'name': name, 'value': {
        '_local': {k: {'$toggle': checked} for k in (optimistic or {})},
        '_patches': {key: {'check': next(iter(optimistic))} if optimistic else {'kind': {'Check': not checked}}}}})


def local(key: str, value: Any) -> Effect:
    return {'kind': 'local', 'key': key, 'value': value}


def save(key: str, value: Any) -> Effect:
    return {'kind': 'save', 'key': key, 'value': value}


def data(value: Any) -> Effect:
    return {'kind': 'data', 'value': value}


def open_surface(surface: str, resource: str = '') -> Effect:
    return {'kind': 'open', 'surface': surface, 'resource': resource}


def add(amount: int = 1) -> dict[str, int]:
    """Resolve an increment against the host's current state, including pending actions."""
    return {'$add': amount}


def template(value: str) -> dict[str, str]:
    """A pending node label with {state_key} substitutions from optimistic state."""
    return {'$template': value}
