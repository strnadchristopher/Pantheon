"""Per-turn client presentation (hidden widget intents, large-paste title preview) through canonical admission.

The Desktop composer types some sends ``display_kind="hidden"`` (goal control, inline-preview decisions,
first-run kickoffs): model-facing text no client may render as a user bubble. A large paste carries a
``title_preview`` that only the session titler reads. Both are facts about ONE admitted turn, committed with
the admission row as ``display_v1`` so a retry, a queued drain or a managed child applies exactly what
was admitted, and bound to that admission's own event, never to a later turn on the same task.
"""
from contextlib import contextmanager
from contextvars import ContextVar

from persistence.core.errors import AuthorityRefusal

HIDDEN = 'hidden'
ORACLE_HANDOFF = 'oracle_handoff'
AGENT_MESSAGE = 'agent_message'
#: What a committed agent message says about its sender; the first two are always there.
SENDER_FIELDS = ('agent_name', 'session_id', 'role', 'project', 'subagent_id', 'subagent_task')
_TITLE_PREVIEW_LIMIT = 1000
_SUBMIT_FIELDS = ('display_kind', 'title_preview')
_display_turn: ContextVar[tuple | None] = ContextVar('display_turn', default=None)
_submission_turn: ContextVar[tuple | None] = ContextVar('submission_turn', default=None)


def submit_display_fields(params):
    """The raw per-turn presentation fields of a ``prompt.submit`` request, forwarded to admission."""
    return {key: params[key] for key in _SUBMIT_FIELDS if key in params}


def admit_display(params):
    """Wire ``display_kind`` / ``title_preview`` -> committed ``display_v1`` (``{}`` when absent).

    Only ``hidden`` is a client-authorable kind; anything else is refused rather than rendered,
    so a typo can never turn machine text into a visible user row."""
    kind, preview = params.get('display_kind'), params.get('title_preview')
    if kind is not None and kind != HIDDEN:
        raise AuthorityRefusal('invalid_params')
    if preview is not None and not isinstance(preview, str):
        raise AuthorityRefusal('invalid_params')
    committed = {}
    if kind:
        committed['kind'] = HIDDEN
    if preview and preview.strip():
        committed['title_preview'] = preview[:_TITLE_PREVIEW_LIMIT]
    return {'display_v1': committed} if committed else {}


def restore_display(committed):
    """A committed ``display_v1`` arriving across a process boundary (managed worker), re-checked by the
    admission validator: only an object admission itself could have committed is accepted."""
    if isinstance(committed, dict) and committed.get('audience') == 'conclave':  # ``conclave.turn_display``
        rest = {key: value for key, value in committed.items() if key != 'audience'}
        return {**(restore_display(rest) if rest else {}), 'audience': 'conclave'}
    if committed == {'kind': ORACLE_HANDOFF}:
        return committed
    if isinstance(committed, dict) and committed.get('kind') == AGENT_MESSAGE:
        sender = committed.get('sender')
        if (set(committed) != {'kind', 'sender'} or not isinstance(sender, dict)
                or not {'agent_name', 'session_id'} <= set(sender) <= set(SENDER_FIELDS)
                or not all(isinstance(v, str) and v for v in sender.values())):
            raise AuthorityRefusal('invalid_params')
        return committed
    if not isinstance(committed, dict) or not committed or set(committed) - {'kind', 'title_preview'}:
        raise AuthorityRefusal('invalid_params')
    wire = {'display_kind': committed.get('kind'), 'title_preview': committed.get('title_preview')}
    if admit_display(wire).get('display_v1') != committed:
        raise AuthorityRefusal('invalid_params')
    return committed


@contextmanager
def display_turn_scope(admission_id, committed):
    token = _display_turn.set((admission_id, committed) if committed else None)
    try:
        yield
    finally:
        _display_turn.reset(token)


@contextmanager
def submission_turn_scope(admission_id, submission_id):
    """Bind the client's ``submission_id`` (the admission's ``request_id``) to the admission's own event.

    The user row this turn persists carries it, so a client whose window closed before the submit ack
    came back can read the stored transcript and tell a send that landed from one that never did."""
    token = _submission_turn.set((admission_id, submission_id) if submission_id else None)
    try:
        yield
    finally:
        _submission_turn.reset(token)


def admission_submission(event):
    """``{'submission_id': ...}`` for the admission ``event`` executes, ``{}`` for any other event."""
    bound = _submission_turn.get()
    if bound is None or event is None or getattr(event, 'message_id', None) != bound[0]:
        return {}
    return {'submission_id': bound[1]}


def admission_display(event):
    """The committed presentation of the admission ``event`` executes (its ``message_id`` is the
    admission id), ``{}`` for any other event: a follow-up on the same task never inherits it."""
    bound = _display_turn.get()
    if bound is None or event is None or getattr(event, 'message_id', None) != bound[0]:
        return {}
    return bound[1]


def sender_metadata(committed):
    """The stored user row's ``agent_message`` key: which agent wrote it, and its thread. ``audience``: the
    view its turn belongs to when its kind does not say (``gateway/conclave.py``)."""
    return {**({AGENT_MESSAGE: committed['sender']} if committed.get('kind') == AGENT_MESSAGE else {}),
            **({'audience': committed['audience']} if committed.get('audience') else {})}


def worker_display_kwargs():
    """``run_conversation`` persistence kwargs of the managed child's single admitted turn."""
    bound = _display_turn.get()
    committed = bound[1] if bound is not None else {}
    metadata = {**sender_metadata(committed),
                **({'title_preview': committed['title_preview']} if committed.get('title_preview') else {})}
    return {**({'persist_user_display_kind': committed['kind']} if committed.get('kind') else {}),
            **({'persist_user_display_metadata': metadata} if metadata else {})}
