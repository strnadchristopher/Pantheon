"""Session-scoped busy preferences and controls of the existing execution only."""
import asyncio
from dataclasses import asdict
from functools import partial
from pathlib import Path

from persistence.core.errors import AuthorityRefusal


def handlers(connection):
    return {
        'config.get': partial(busy_config, connection),
        'config.set': partial(busy_config, connection, write=True),
        'session.steer': partial(correct, connection, verb='steer'),
        'session.redirect': partial(correct, connection, verb='redirect'),
    }


def authorize(connection, ref, params, capability):
    connection.authority.authorize(connection.actor, ref, capability)
    # The contract's ``profile`` is nullable; null means this owner, as an omitted key does.
    if params.get('profile') is not None:
        from hermes_cli.profiles import profile_matches_home
        profile = params['profile']
        if not isinstance(profile, str):
            raise AuthorityRefusal('invalid_params')
        if profile and not profile_matches_home(profile, Path(connection.authority.profile_id)):
            raise AuthorityRefusal('profile_mismatch')


async def busy_config(connection, ref, params, *, write=False):
    if write and params.get('key') == 'model':
        # The legacy picker verb. On the owner a model pick is ``session.mutate`` operation=model
        # (revision-fenced, retry-idempotent, selection-guarded); a config write would bypass all
        # three. Refused before authorization or any read: nothing is written or deferred.
        raise AuthorityRefusal('use_session_mutation_model')
    allowed = {'session_id', 'profile', 'key'} | ({'value'} if write else set())
    if params.get('key') == 'verbose' and not set(params) - allowed and ref.session_id:
        return verbose_config(connection, ref, params, write)
    if params.get('key') == 'show_reasoning' and not set(params) - allowed and ref.session_id:
        return show_reasoning_config(connection, ref, params, write)
    if params.get('key') == 'service_tier' and write and not set(params) - allowed and ref.session_id:
        return service_tier_config(connection, ref, params)
    if params.get('key') == 'yolo' and not set(params) - allowed and ref.session_id:
        return await yolo_config(connection, ref, params, write)
    if (set(params) - allowed or not ref.session_id or params.get('key') != 'busy'
            or (write and params.get('value') not in ('interrupt', 'steer', 'queue'))):
        raise AuthorityRefusal('invalid_params')
    authorize(connection, ref, params, 'session:control' if write else 'session:read')
    authority = connection.authority
    live = authority.sessions[ref.session_id]
    if write:
        # UI negotiation is not a settings write and must not rebuild frozen
        # launch policy, toolsets, history, or the retained AIAgent.
        live.busy_input_mode = params['value']
    value = getattr(live, 'busy_input_mode', None)
    if value is None:
        from gateway.session_policy import policy_for_source
        policy = policy_for_source(authority.runner, live.source)
        # Main's TUI defaulted to ``queue`` (``ui-tui/src/app/useConfigSync.ts`` TUI_BUSY_DEFAULT): in a
        # full-screen composer the next prompt is authored while the agent streams, and an unintended
        # interrupt loses work. Only an explicit ``display.busy_input_mode`` overrides it; every other
        # surface keeps the framework default ``interrupt``.
        fallback = 'queue' if policy is not None and getattr(policy, 'source', None) == 'tui' else 'interrupt'
        display = (policy.config().get('display') or {}) if policy else {}
        value = (display.get('busy_input_mode') or fallback if policy else
                 authority.runner._effective_busy_input_mode(live.source))
        if value not in ('interrupt', 'steer', 'queue'):
            value = fallback
    return {'key': 'busy', 'value': value, 'scope': 'session'}


_VERBOSE_CYCLE = ('off', 'new', 'all', 'verbose')


def verbose_config(connection, ref, params, write):
    """Session-scoped /verbose: the tool-progress mode the next tool events of
    this session render with (read by TurnRunner), like busy never a settings write."""
    value = params.get('value')
    if write and value not in (*_VERBOSE_CYCLE, 'cycle'):
        raise AuthorityRefusal('invalid_params')
    authorize(connection, ref, params, 'session:control' if write else 'session:read')
    live = connection.authority.sessions[ref.session_id]
    current = getattr(live, 'tool_progress_mode', None) or 'all'
    if write:
        live.tool_progress_mode = current = (
            _VERBOSE_CYCLE[(_VERBOSE_CYCLE.index(current) + 1) % 4] if value == 'cycle' else value)
    return {'key': 'verbose', 'value': current, 'scope': 'session'}


def show_reasoning_config(connection, ref, params, write):
    """Session-scoped reasoning display (the classic CLI's ``/reasoning show|hide`` and verbose
    reasoning): whether a local-viewer turn of this session streams ``reasoning.delta``. Unset, it
    reports the launch default the turn uses. Never a settings write."""
    value = params.get('value')
    word = str(value).strip().lower()
    if write and word not in _YOLO_WORDS:
        raise AuthorityRefusal('invalid_params')
    authorize(connection, ref, params, 'session:control' if write else 'session:read')
    live = connection.authority.sessions[ref.session_id]
    if write:
        live.show_reasoning = _YOLO_WORDS[word]
    shown = getattr(live, 'show_reasoning', None)
    if shown is None:
        from gateway.local_viewer_events import launch_shows_reasoning
        from gateway.session_policy import policy_for_source
        shown = launch_shows_reasoning(policy_for_source(connection.authority.runner, live.source),
                                       connection.authority)
    return {'key': 'show_reasoning', 'value': '1' if shown is True else '0', 'scope': 'session'}


def service_tier_config(connection, ref, params):
    """Session-scoped ``/fast`` (the classic CLI's tier pick, ``normal`` clears to normal): the
    session's service-tier override the next turn's agent reads (``current_service_tier``), never a
    settings write. ``--global`` persistence stays the client's own config.yaml write."""
    from agent.fast_mode import parse_exact_service_tier
    try:
        tier = parse_exact_service_tier(params.get('value')) if isinstance(params.get('value'), str) else None
    except ValueError:
        tier = None
    if tier is None:
        raise AuthorityRefusal('invalid_params')
    authorize(connection, ref, params, 'session:control')
    live = connection.authority.sessions[ref.session_id]
    connection.authority.runner._set_session_service_tier_override(live.route, tier or None)
    from gateway.session_local import publish_local_session_info, service_tier_fast
    publish_local_session_info(
        connection.authority,
        ref,
        {'service_tier': tier or '', 'fast': service_tier_fast(connection.authority, ref, tier or '')},
    )
    return {'key': 'service_tier', 'value': tier or 'normal', 'scope': 'session'}


_YOLO_WORDS = {'1': True, 'on': True, 'true': True, '0': False, 'off': False, 'false': False}


async def yolo_config(connection, ref, params, write):
    """Session-scoped /yolo (TUI slash + Shift+Tab, Desktop toggle): this session's approval bypass,
    never HERMES_YOLO_MODE or approvals.mode. A ``--yolo`` launch is seeded first, so revoking it
    here is not re-enabled by the next turn's launch seeding. The write goes through the shared
    ``approval.yolo.toggle_session_yolo`` contract on the route's persisted copy
    (``SessionEntry.yolo``, restored by ``restore_gateway_yolo``), like the messaging
    ``/yolo``: persisted before the live flip, so an OFF here is not revived by the next turn."""
    value = params.get('value')
    if write and value is not None and str(value).strip().lower() not in _YOLO_WORDS:
        raise AuthorityRefusal('invalid_params')
    authorize(connection, ref, params, 'session:control' if write else 'session:read')
    from gateway.session_policy import policy_for_source
    from approval.gate import is_session_yolo_enabled
    from approval.yolo import restore_gateway_yolo, toggle_session_yolo
    live = connection.authority.sessions[ref.session_id]
    runner = connection.authority.runner
    policy = policy_for_source(runner, live.source)
    store = getattr(runner, 'session_store', None)
    entry = await runner.async_session_store.lookup_by_session_key(live.route) if store is not None else None
    restore_gateway_yolo(live.route, getattr(entry, 'yolo', None), launch=bool(policy is not None and policy.yolo))
    # After a restart only the persisted copy is set until the next turn re-arms it: still ON.
    persisted = getattr(entry, 'yolo', False) is True
    enabled = is_session_yolo_enabled(live.route) or persisted
    if write:
        persist = (lambda on: store.set_session_yolo(live.route, on)) if store is not None else None
        # Off the loop: the persist is a routing-store write (thread-safe), as in the messaging /yolo.
        enabled = await asyncio.to_thread(
            toggle_session_yolo, live.route, None if value is None else _YOLO_WORDS[str(value).strip().lower()],
            persisted=persisted, persist=persist)
    return {'key': 'yolo', 'value': '1' if enabled else '0', 'scope': 'session'}


def adopts_owner_agent(authority, ref):
    """The claimed turn runs an in-process owner agent, which adopt_agent hands latched steers to;
    a cron job or a managed worker has no steer seam, so a latch there would be acknowledged and lost."""
    from gateway.session_managed_worker import managed_policy
    from gateway.session_policy import policy_for_source
    try:
        policy = policy_for_source(authority.runner, authority.sessions[ref.session_id].source)
        return not (policy is not None and policy.source == 'cron') and managed_policy(authority, ref) is None
    except AuthorityRefusal:
        return False


def person_input_joined(authority, ref):
    """An accepted ``session.steer``/``session.redirect`` joined the running turn: its event no
    longer answers only a Hermes producer, so ``turn_origin()`` reads ``None`` for the rest of it."""
    from gateway.session_detached import running_key
    runner = authority.runner
    peek = getattr(runner, '_peek_session_state', None)
    state = peek(running_key(runner, authority.sessions[ref.session_id].route, ref.session_id)) if peek else None
    running = state.turn.running_event() if state is not None else None
    if running is not None:
        running.clear_turn_origin()


def _attachments_valid(value):
    """The checks ``session_ingress_media.admit_attachments`` makes of prompt.submit's attachments
    (shape, image mime, count, a staged file in the image cache), run before any text is steered."""
    from gateway.platforms.base import get_image_cache_dir
    from gateway.session_ingress_media import _ATTACHMENT_LIMIT, _ATTACHMENT_MIMES
    if (not isinstance(value, list) or not value or len(value) > _ATTACHMENT_LIMIT
            or any(not isinstance(item, dict) or set(item) != {'path', 'mime'} or not isinstance(item['path'], str)
                   or item['mime'] not in _ATTACHMENT_MIMES for item in value)):
        return False
    staging = get_image_cache_dir().resolve()
    paths = [Path(item['path']) for item in value]
    return all(path.is_absolute() and path.resolve().parent == staging and path.is_file() for path in paths)


async def steer_with_attachments(connection, ref, params):
    """``steer-attachments-v1``. A steer reaches the running agent as text only (``AIAgent.steer`` joins
    it into the next tool result; Codex ``turn/steer`` is text too), so non-text content cannot join
    the turn. The text is steered now and the same text with its attachments is admitted as a queued
    prompt (the next turn), exactly as ``prompt.submit`` would admit it: ``attachments_queued: true``
    and that admission's ``admission_id`` say so. A steer the turn did not take (``rejected``, a voice
    stop) queues nothing: the attachments stay with the client, as the text does."""
    if not _attachments_valid(params['attachments']):
        raise AuthorityRefusal('invalid_params', field='attachments')
    import uuid
    queued = {'session_id': ref.session_id, 'text': params['text'], 'attachments': params['attachments'],
              'submission_id': params.get('submission_id') or f'steer-{uuid.uuid4()}', 'queued': True}
    connection.submission(ref, queued)  # a stranger / malformed request is refused before any text is steered
    steer = {key: value for key, value in params.items() if key not in ('attachments', 'submission_id')}
    steered = await correct(connection, ref, steer, verb='steer')
    if steered.get('status') != 'queued':
        return steered
    receipt = await connection.submit(ref, queued)
    return {**steered, 'attachments_queued': True, 'admission_id': receipt['admission_id']}


async def correct(connection, ref, params, *, verb):
    # steer-attachments-v1: a steer may carry prompt.submit's ``attachments`` (and the ``submission_id``
    # their queued admission is admitted under); a redirect never does.
    extra = {'attachments', 'submission_id'} if verb == 'steer' else set()
    if (set(params) - {'session_id', 'profile', 'text', 'execution_generation', 'voice_aside'} - extra
            or not isinstance(params.get('text'), str) or not params['text'].strip()
            or type(params.get('execution_generation')) is not int
            or params.get('submission_id') is not None and not (
                isinstance(params['submission_id'], str) and params['submission_id'])):
        raise AuthorityRefusal('invalid_params')
    from agent.voice_turn_route import parse_voice_aside
    try:
        voice = parse_voice_aside(params.get('voice_aside'))  # said aloud, per the client that heard it
    except ValueError:
        raise AuthorityRefusal('invalid_params') from None
    authorize(connection, ref, params, 'session:control')
    if params.get('attachments') is not None and params.get('submission_id') is None:
        return await steer_with_attachments(connection, ref, params)
    # TUI-26: text typed during a running turn in Ink's interrupt/steer busy modes arrives here, not
    # at prompt.submit. A bare stop phrase in a LOCAL voice chat ends the chat and reaches no agent,
    # whatever generation is running.
    voice_stop = getattr(connection, '_typed_voice_stop', None)
    if voice_stop is not None and await voice_stop(ref, params):
        return {'voice_stopped': True}
    if params.get('submission_id') is not None:
        return await durable_steer(connection, ref, params)
    return await correct_running(connection.authority, ref, params['execution_generation'], params['text'],
                                 verb=verb, voice=voice)


async def durable_steer(connection, ref, params):
    """``durable-steer-v1`` (docs/delivery-contract.md): the steer is admitted under the client's
    ``submission_id`` before anything else, then handed to the running turn as ``prompt.steer_queued``
    hands over a queued row. A turn that cannot take it leaves it queued, so it runs next: once saved, a
    steer is never refused. An exact retry answers the same admission and steers nothing twice."""
    from gateway.session_persistence import authority_persistence
    from gateway.session_queued_controls import steer_own, steer_when_adopted
    from persistence.authority.admissions import steer_replayed
    authority, generation = connection.authority, params['execution_generation']
    queued = {key: params[key] for key in ('text', 'submission_id', 'voice_aside', 'attachments')
              if params.get(key) is not None}
    if 'attachments' in queued and not _attachments_valid(queued['attachments']):
        raise AuthorityRefusal('invalid_params', field='attachments')
    receipt = await connection.submit(ref, {'session_id': ref.session_id, **queued, 'queued': True})
    admission_id = receipt['admission_id']
    if receipt['status'] == 'queued' and authority._handle(ref).execution_generation == generation:
        try:
            await steer_own(connection, ref, admission_id)
        except AuthorityRefusal:
            steer_when_adopted(connection, ref, admission_id, generation)
    row = await asyncio.to_thread(authority_persistence(authority).admissions.get, admission_id=admission_id)
    steered = row is not None and steer_replayed({'status': row.status, 'outcome': row.outcome})
    return {'status': 'queued', 'text': params['text'], 'execution_generation': generation,
            'authority_epoch': authority.epoch, 'admission_id': admission_id,
            'disposition': 'steered' if steered else 'next_turn',
            **({'attachments_queued': True} if 'attachments' in queued else {})}


async def correct_running(authority, ref, generation, text, *, verb='steer', voice=None):
    """Apply an authorized correction to the specified running generation."""
    spoken = {'voice': voice} if voice else {}

    def apply():
        # Managed workers have a separate control channel, not a cached owner
        # agent. Refuse explicitly instead of acknowledging undeliverable text.
        if ref.session_id in getattr(authority, '_managed_workers', {}):
            raise AuthorityRefusal('unsupported_control')
        # Accepted for this exact claim before its turn built an agent: steer_agent latches it for
        # the agent this generation adopts, never a later one.
        agent, latched = authority.steer_agent(ref, generation, text if verb == 'steer' else None, voice)
        if latched:
            person_input_joined(authority, ref)
            return {'status': 'queued', 'text': text, 'execution_generation': generation,
                    'authority_epoch': authority.epoch}
        # A claim can outlive the agent that carried it (a reaped turn the client still believes is
        # running), and a redirect in the build window has no agent to queue behind. Nothing live can
        # take the text, so answer 'rejected' — the wire contract's "not corrected, queue it as the
        # next prompt" (desktop SessionRedirectResponse, tui_gateway's idle-steer reply). Raising here
        # made clients discard the message (#141644). ``delivered: False`` is the confirmation a
        # client may re-admit on: the live-agent 'rejected' below can follow delivery.
        if agent is None:
            return {'status': 'rejected', 'text': text, 'execution_generation': generation,
                    'authority_epoch': authority.epoch, 'delivered': False}
        method = getattr(agent, verb, None)
        if not callable(method):
            raise AuthorityRefusal('execution_not_ready')
        accepted = method(text, **spoken)
        if accepted:
            person_input_joined(authority, ref)
        return {'status': ({'steer': 'queued', 'redirect': 'redirected'}[verb] if accepted else 'rejected'),
                'text': text, 'execution_generation': generation,
                'authority_epoch': authority.epoch}

    return await authority.with_running_generation_async(ref.session_id, generation, apply)


async def interrupt_session(authority, actor, ref, params):
    from gateway.session_managed_worker import interrupt_managed
    from gateway.session_queue_hold import hold
    generation, hold_queue = params.get('execution_generation'), params.get('hold_queue') is True

    # ``hold_queue``: a person's Stop, not an interrupt that exists to reach the queue (send-now).
    # Held in the same loop step the turn was stopped in: its drain cannot claim the next row first. A Stop of a
    # returned claim still has its message to cancel after that step (gateway/session_claim_return.py).
    def arm_hold(_stopped=None):
        if hold_queue:
            hold(authority, ref, generation)
    if interrupt_managed(authority, actor, ref, generation):
        handle = authority._handle(ref)
        arm_hold()
    else:
        handle = await authority.interrupt(actor, ref, generation, on_stopped=arm_hold)
    # A returned claim has no turn to resume, and the next claim takes its generation again: no note for it.
    if hold_queue and authority.sessions[ref.session_id].returned_generation != generation:
        # Durable before the stop settles: a process that dies first must not resume this turn.
        from gateway.session_persistence import authority_persistence
        from gateway.session_restart_resume import note_stop
        await asyncio.to_thread(note_stop, authority_persistence(authority), ref.session_id,
                                params.get('execution_generation'))
    return asdict(handle)
