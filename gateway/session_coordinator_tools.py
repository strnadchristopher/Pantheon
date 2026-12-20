"""Admission-scoped model tools shared by Home and Project Manager turns."""
import asyncio
from contextlib import contextmanager
from contextvars import Context
from functools import partial
import hashlib
import json

from pydantic import ValidationError

from gateway.session_authorities import require_serving
from gateway.session_persistence import authority_persistence
from persistence.core.errors import AuthorityRefusal

RECAP_INSTRUCTION = (
    'Keep the final reply concise. Open it with a one-line recap of the outcome in under '
    '12 words, such as "Sidebar reordered, PR opened." Then include the result, '
    'verification, and any blocker.'
)


def assignment_digest(admission_id, project_id, brief):
    return hashlib.sha256(json.dumps((admission_id, project_id, ' '.join(brief.split()))).encode()).hexdigest()


def bounded_facts(items, *, limit, chars, more=None):
    """Keep the highest-priority facts in valid JSON within the prompt budget. With ``more``, a
    final ``{more: n}`` entry counts the facts left out, so a summary never reads as complete."""
    encoded = []
    # Room for the count entry is kept back, so the JSON stays within ``chars`` with it.
    size = 2 + (len(json.dumps({more: len(items)})) + 1 if more else 0)
    for item in items[:limit]:
        entry = json.dumps(item, ensure_ascii=False, separators=(',', ':'))
        size += len(entry) + bool(encoded)
        if size > chars:
            break
        encoded.append(entry)
    if more and len(encoded) < len(items):
        encoded.append(json.dumps({more: len(items) - len(encoded)}, separators=(',', ':')))
    return '[' + ','.join(encoded) + ']'


def check_claim(authority, ref, row, generation):
    require_serving(authority)
    authority._require_admission_open()
    if (authority.executing.get(ref.session_id) != generation or row['generation'] != generation
            or ref.session_id in authority.pending_stops):
        raise AuthorityRefusal('stale_generation')


@contextmanager
def without_tools(ctx):
    enabled, disabled = ctx.enabled_toolsets, ctx.disabled_toolsets
    ctx.enabled_toolsets, ctx.disabled_toolsets = [], ['all']
    try:
        yield
    finally:
        ctx.enabled_toolsets, ctx.disabled_toolsets = enabled, disabled


def tool_turn(bound, owner, policy):
    return (bound is not None and owner is not None and (bound[0], bound[1].session_id) == owner[:2]
            and policy is not None and not (policy.safe_mode or policy.ignore_user_config or policy.editor_mcp_json))


def _reaction_available():
    from agent.delegation_context import is_delegated_child_context
    return not is_delegated_child_context()


@contextmanager
def reaction_scope(ctx, owner, policy):
    from gateway.session_home import is_home
    from gateway.session_home_dispatch import completion_turn
    from gateway.session_project_manager import is_project_manager
    if owner is None or policy is None or policy.safe_mode or policy.ignore_user_config or completion_turn():
        yield
        return
    store = getattr(owner[0], 'persistence', None)
    if store is None or not (is_home(store, owner[1]) or is_project_manager(store, owner[1])):
        yield
        return
    from tools.react_to_message_tool import REACT_TO_MESSAGE_SCHEMA, handle_reaction
    from tools.registry import current_session_tool_scope, no_cache_check_fn, registry, session_tool_scope, tool_error

    def react(args, **kwargs):
        if not _reaction_available():
            return tool_error('This reaction is available only in the coordinator turn.')
        return handle_reaction(args, **kwargs)

    scope = current_session_tool_scope() or str(store.scope.profile_dir / '.coordinator-reaction' /
                                                f'{owner[1]}-{owner[2]}')
    toolset = 'coordinator_reaction'
    registry.register('react_to_message', toolset, REACT_TO_MESSAGE_SCHEMA, react,
                      check_fn=no_cache_check_fn(_reaction_available), self_checked_args=('emoji',),
                      emoji='💛', override=True, scope=scope)
    toolsets = ctx.enabled_toolsets
    ctx.enabled_toolsets = [*toolsets, toolset]
    try:
        with session_tool_scope(scope):
            yield
    finally:
        ctx.enabled_toolsets = toolsets
        registry.deregister('react_to_message', scope=scope)

@contextmanager
def scoped_tools(ctx, bound, owner, *, coordinator, toolset, tools):
    from tools.registry import registry, session_tool_scope
    authority, ref, row = bound
    scope = str(authority_persistence(authority).scope.profile_dir / ('.' + toolset.replace('_', '-')) /
                row['admission_id'])
    physical = ctx.session_id

    def handle(model, operation, invalid, offline, args, *, session_id=None, task_id=None, turn_origin=None):
        from agent.delegation_context import is_delegated_child_context
        if (turn_origin or is_delegated_child_context()
                or (session_id not in {physical, ref.session_id} and task_id != physical)):
            return json.dumps({'error': f'This tool is available only in the active {coordinator} turn.'})
        try:
            request = model.model_validate(args)
        except ValidationError:
            return json.dumps({'error': invalid})
        loop = authority._loop
        if loop is None or not loop.is_running():
            return json.dumps({'error': offline})
        # The operation binds the owning profile itself, without inheriting a worker's context.
        future = Context().run(asyncio.run_coroutine_threadsafe,
                               operation(authority, ref, row, owner[2], request), loop)
        try:
            return json.dumps(future.result())
        except AuthorityRefusal as exc:
            return json.dumps({'error': exc.detail or exc.reason})

    registered = []
    toolsets = ctx.enabled_toolsets
    try:
        for schema, model, operation, invalid, offline in tools:
            name = schema['name']
            registry.register(name, toolset, schema, partial(handle, model, operation, invalid, offline), scope=scope)
            registered.append(name)
        ctx.enabled_toolsets = [*toolsets, toolset]
        with session_tool_scope(scope):
            yield
    finally:
        ctx.enabled_toolsets = toolsets
        for name in registered:
            registry.deregister(name, scope=scope)
