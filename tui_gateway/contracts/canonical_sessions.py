"""Shared method names whose canonical session wire differs from standalone serve.

Reuse upstream authority-only value shapes; these overrides do not widen METHODS.
"""
from typing import Literal

from pydantic import Field, RootModel

from .base import JsonValue, Params, Payload, Result
from .common import CanonicalClientIdentity, ProfileParams, TranscriptMessage, VoiceAside
from .connectors_operation import ConnectionRequestPayload
from .sessions import OpenRequestEntry, TodoState
from .canonical import (AdmissionStatus, CanonicalClientLabel, CanonicalSessionRef, PromptResponseResult,
                        SessionInventoryFields)
from .registry import canonical_method, event
from .usage_hold import UsageHold


class CanonicalSessionParams(ProfileParams):
    session_id: str


class CanonicalCreateParams(ProfileParams):
    request_id: str | None = None
    source: Literal['cli', 'tui', 'gui', 'acp', 'tool', 'oneshot'] = 'cli'
    cwd: str | None = None
    # The sessions-row ``cwd`` when it differs from the execution ``cwd`` (the classic CLI records
    # main's stamp: the launch dir, ``""`` = none); ``cwd`` stays where the tools run.
    row_cwd: str | None = None
    # Explicit project id stamped on the new sessions row (row metadata only; never enters policy/prompt).
    project_id: str | None = None
    model: str | None = None
    provider: str | None = None
    base_url: str | None = None
    api_key: str | None = None
    toolsets: list[str] | None = None
    reasoning: str | None = None
    max_turns: int | str | None = None
    ignore_rules: bool = False
    yolo: bool = False
    safe_mode: bool = False
    ignore_user_config: bool = False
    skills: list[str] | None = None
    checkpoints: bool = False
    accept_hooks: bool = False
    pass_session_id: bool = False
    editor: dict[str, JsonValue] | None = None
    title: str | None = None
    hidden: bool = False
    follow_profile_config: bool | None = None
    service_tier: str | None = None
    cwd_explicit: bool | None = None
    # Wall-clock budget per run in seconds (the classic CLI's `--run-budget`).
    run_budget: float | None = None
    # The classic CLI's `-v`: the session agent's status lines are not quieted.
    verbose: bool = False
    # A shell-launched client's allowlisted environment (HERMES_* behaviour values, toolchain PATH/venv),
    # applied to this session only; never echoed in ``launch_request``.
    client_env: dict[str, str] | None = None
    # The creating client's self-declared label, echoed as ``session.info.client``; no policy reads it.
    client: CanonicalClientIdentity | None = None


class CanonicalResumeParams(ProfileParams):
    # session_id is only a first-use Home migration candidate.
    home: bool = False
    session_id: str = ''
    title: str | None = None
    # Bare `-c` / `--resume latest`: the owner resolves the most recent session of this surface
    # family (``workspace`` = the caller's git root / cwd, tried first).
    latest: Literal['cli', 'tui'] | None = None
    workspace: str | None = None
    source: str | None = None
    editor: dict[str, JsonValue] | None = None
    # Re-supplies a launch-only key a restart revoked; never durable, must match the launch's.
    api_key: str | None = None
    defer_history: bool = False
    omit_messages: bool = False
    cols: int | None = None
    # A renderer (the Ink TUI) asks for main's display projection of the same rows
    # (``tui_gateway.session_history._history_to_messages``) as ``display_messages``.
    display_projection: bool = False
    # With ``display_projection``: the caller renders ``display_messages``, so ``messages`` keeps every row
    # but each tool result carries only its ``MEDIA:`` lines or a failed result's ``{"ok":false}``.
    display_only: bool = False
    # Set false to omit CLI/Ink banner inventory (``system_prompt``, ``tools``, ``skills``, ``mcp_servers``)
    # from ``info`` for clients that only render session metadata.
    include_inventory: bool = True
    # ``compact-wire-v2`` conditional & append-only delta resume fields.
    if_none_match: str | None = None
    after_message_count: int | None = None
    after_display_count: int | None = None
    prefix_etag: str | None = None
    compact_artifacts: bool = False


class CanonicalSessionHandle(Result):
    ref: CanonicalSessionRef
    instance_id: str
    authority_epoch: int
    revision: int
    execution_generation: int
    execution_state: Literal['idle', 'running', 'waiting', 'unknown', 'terminal']


class CanonicalAttachment(Result):
    path: str
    mime: str


class CanonicalPendingAdmission(AdmissionStatus):
    input_id: str
    text: str
    # The queued-row verbs the owner serves for this row: ``steer`` (``prompt.steer_queued``) and
    # ``replace`` (``prompt.replace_queued``). Absent from an owner that predates them.
    controls: list[Literal['steer', 'replace']] | None = None
    # A queued admission in transfer to the running turn (``prompt.steer_queued``): listed ``started``
    # until that turn settles it, but it returns to ``queued`` if its text never reached the turn, so a
    # client keeps it at its queued rank. Absent from an owner that predates it.
    steering: bool | None = None
    # The label the submitting connection announced (attribution only), and whether the gateway admitted
    # it for an automation: a viewer that did not send the turn shows where it came from. Absent from an
    # owner that predates them.
    client: CanonicalClientLabel | None = None
    automation: bool | None = None
    #: ``hidden``: model-facing text (a widget intent, a goal control) no client shows as a user bubble.
    #: ``agent_message``: another project agent wrote it (server-side only).
    #: ``oracle_handoff``: Oracle sent it to a Project Manager on the user's behalf (server-side only).
    display_kind: Literal['hidden', 'oracle_handoff', 'agent_message'] | None = None
    # Which of the main agent's two views the input belongs to. Absent from an owner that predates it.
    audience: Literal['main', 'conclave'] | None = None
    # Its pictures and files, at paths a remote client can load. Absent from an owner that predates them.
    attachments: list[CanonicalAttachment] | None = None


class CanonicalPendingPrompt(Result):
    kind: Literal['approval', 'clarify']
    prompt_id: str
    execution_generation: int
    choices: list[str]
    command: str | None = None
    description: str | None = None
    edit: dict[str, JsonValue] | None = None
    question: str | None = None
    multi_select: bool | None = None
    # Local viewer turns: the seconds the gateway waits before it gives up on this prompt.
    timeout_s: int | None = None
    # In a snapshot: the seconds of ``timeout_s`` still left when it was read.
    remaining_s: int | None = None
    # An approval's gate may say what it touches (full paths) and, in a few words, why it asks.
    targets: list[str] | None = None
    why: str | None = None


class CanonicalMissedApproval(Result):
    """An approval that ran out with nobody answering; settle it with ``approval.missed``."""
    prompt_id: str
    at: float
    command: str | None = None
    description: str | None = None
    targets: list[str] | None = None
    why: str | None = None
    timeout_s: int | None = None


class SessionProjectBadge(Result):
    """The project a session belongs to, as a session row or info shows it."""

    id: str
    name: str
    color: str


class CanonicalSnapshotInfo(SessionInventoryFields):
    desktop_protocol: Literal['hermes-gateway-v1']
    source: str | None = None
    # A delegated child's stored lineage (``gateway.session_local.subagent_lineage``): only subagent
    # sessions carry them. Absent from an owner that predates them.
    parent_session_id: str | None = None
    parent_title: str | None = None
    model: str | None = None
    lazy: bool | None = None
    profile_id: str | None = None
    profile_name: str | None = None
    cwd: str | None = None
    edit_approval_policy: Literal['ask', 'workspace_session', 'session'] | None = None
    launch_request: dict[str, JsonValue] | None = None
    # ``session.info``'s ``client``: create and resume return the same projection.
    client: CanonicalClientLabel | None = None
    reasoning_effort: str | None = None
    reasoning_effort_wire: str | None = None
    service_tier: str | None = None
    fast: bool | None = None
    title: str | None = None
    # SQLite stores 0/1; the wire is a JSON boolean so Desktop's ``archived === true`` probe matches.
    archived: bool | None = None
    canonical_bot_chat: bool | None = None
    started_at: float | None = None
    last_active_at: float | None = None
    yolo: bool | None = None
    api_mode: str | None = None
    tool_count: int | None = None
    credential_hint: str | None = None
    # ``session.info``'s session-start notice: ``session.create`` returns the same projection.
    config_warning: str | None = None
    # Desktop Auto mode (``gateway/session_assist.py``): the pinned model came from first-prompt routing.
    auto_routed: bool | None = None
    route_tier: Literal['quick', 'everyday', 'visual', 'design', 'hard', 'frontier'] | None = None
    route_reason: str | None = None
    # The session's own project (``session.set_project`` / detection). ``project`` above is the folder
    # project its cwd falls in, a different thing.
    session_project: SessionProjectBadge | None = None
    # The agent who owns this project thread, or this Project Manager's own name.
    agent_name: str | None = None
    manager_name: str | None = None


class CanonicalSnapshot(Result):
    session_id: str
    stored_session_id: str
    messages: list[TranscriptMessage]
    # True when the resume asked ``omit_messages``: ``messages`` is empty and the client pages the transcript.
    messages_omitted: bool | None = None
    # Present only when ``display_projection`` was asked: the rows as main's TUI rendered them.
    display_messages: list[TranscriptMessage] | None = None
    # With ``display_projection`` while a turn runs: the active display segment so far at the snapshot's
    # watermark (``session_events.stream_text_at``). ``None`` when the replay ring no longer holds it
    # (epoch moved); ``''`` when the segment has no text yet. Absent when the session is not running.
    stream_text: str | None = None
    message_count: int
    running: bool
    authority_epoch: int
    replay_epoch: str
    last_sequence: int
    subscription_id: str
    revision: int
    execution_generation: int
    pending: list[CanonicalPendingAdmission]
    # A person's Stop holds the queued rows (``session.interrupt hold_queue``). Absent from an owner
    # that predates the hold, whose clients must not send ``hold_queue``.
    queue_held: bool | None = None
    # The open usage hold, or null; absent from an owner without the ``usage_hold`` feature.
    usage_hold: UsageHold | None = None
    prompts: list[CanonicalPendingPrompt]
    info: CanonicalSnapshotInfo
    missed_approval: CanonicalMissedApproval | None = None
    # The open ``manage_connections`` card, so a resume restores it while the tool waits.
    pending_connection: ConnectionRequestPayload | None = None
    # The session's todo snapshot (its transcript's newest todo result); null when it has none.
    todo_state: TodoState | None = None
    # The owner's server→client requests still unanswered (``session_server_requests.open_requests``).
    open_requests: list[OpenRequestEntry] | None = None
    # ``compact-wire-v2`` conditional & delta resume metadata.
    transcript_etag: str | None = None
    prefix_etag: str | None = None
    not_modified: bool | None = None
    delta: bool | None = None
    base_message_count: int | None = None
    base_display_count: int | None = None


class CanonicalListParams(ProfileParams):
    scope: Literal['live', 'stored'] = 'live'
    limit: int = 200
    title: str | None = None
    include_hidden: bool = False
    # Only conversations of this folder, judged on each conversation's first row by the classic CLI's
    # ``pantheon -c`` rule (``persistence.conversation.sessions.workspace_key``): its git repo root equals this, or
    # (no root recorded) its cwd is this folder or under it. Pass the caller's repo root (else its cwd).
    workspace: str | None = None
    # Each row also carries the picker fields below (off by default: a live-list poll does not pay for them).
    picker: bool = False
    # Leave out scheduler (cron) runs, as the REST sidebar's recents do (``exclude=cron``).
    chats_only: bool = False
    # Stored scope only. ``query``: conversations whose title or id contains this text (1-200 characters).
    # ``cursor``: an earlier stored page's ``next_cursor``, valid only with that page's ``workspace``,
    # ``query`` and ``include_hidden``.
    query: str | None = None
    cursor: str | None = None
    archived: Literal['exclude', 'only', 'include'] = 'exclude'
    # Omit redundant/unused row fields (``id``, ``last_reply``, ``cwd``, ``git_branch``, ``workspace``, nulls).
    compact: bool = False
    # Conditional list read: when this matches the page's ``etag``, ``sessions`` is empty and ``not_modified`` is true.
    if_none_match: str | None = None


class CanonicalSessionListRow(Result):
    session_id: str
    id: str | None = None
    title: str
    source: str | None = None
    started_at: float | None = None
    message_count: int | None = None
    running: bool
    archived: bool = False
    model: str | None = None
    resolved_id: str | None = None
    root_title: str | None = None
    # Picker fields, only with ``picker: true`` (``gateway/session_picker_fields.py``). From the
    # conversation's first row: ``cwd`` and ``workspace`` (its ``workspace_key``, the row the filter
    # reads). From its current segment (the compression tip, as the stored listing projects it): the
    # first prompt there (``preview``), the newest reply (``last_reply``, shortened as ``preview`` is;
    # a compaction handoff is no reply), ``git_branch``, ``last_active_at`` and ``pinned``.
    preview: str | None = None
    last_reply: str | None = None
    cwd: str | None = None
    git_branch: str | None = None
    workspace: str | None = None
    last_active_at: float | None = None
    pinned: bool | None = None
    # The session's project (null: none, detached, or deleted) and read state (activity newer than the
    # shared ``last_read_at`` watermark). Absent from an owner that predates them.
    project: SessionProjectBadge | None = None
    project_manager: str | None = None
    # The agent who owns this project thread; never part of ``title``.
    agent_name: str | None = None
    unread: bool | None = None
    # The one line a row shows under its title (G3, ``gateway/session_latest.py``): while a turn runs,
    # its newest action ("Editing workspace.rs"); otherwise the newest user or assistant message. Plain
    # text, one line, at most 120 characters. With ``picker`` or ``query``; null when there is nothing yet.
    latest: str | None = None
    latest_kind: Literal['action', 'assistant', 'user'] | None = None
    # Only on ``session.active_chats`` rows: when the chat joined the shared Active list.
    active_since: float | None = None


class CanonicalListResult(Result):
    sessions: list[CanonicalSessionListRow]
    scope: Literal['stored', 'live']
    # Stored scope: null once the listing is exhausted (a last page may be empty). Live scope: absent.
    next_cursor: str | None = None
    etag: str | None = None
    not_modified: bool | None = None


class CanonicalAttachment(Params):
    path: str
    mime: str


class CanonicalTurnAuthor(Params):
    id: str | None = None
    name: str | None = None
    is_bot: bool = False
    origin: str | None = None


class CanonicalModelOverride(Params):
    model: str
    provider: str | None = None
    # ``/model B --once --reasoning X``: this admission alone runs level X. The owner refuses a level
    # ``parse_reasoning_effort`` cannot read (``gateway/session_cli_turn.py``).
    reasoning: str | None = None


class CanonicalSubmitParams(CanonicalSessionParams):
    text: str
    submission_id: str | None = None
    input_id: str | None = None
    queued: bool = False
    attachments: list[CanonicalAttachment] | None = None
    finite: bool = False
    unattended: bool = False
    # A Hermes turn ran this finite submitter (``agent.turn_lineage``). It only removes trust (no
    # remote repository writes under ``single_query_mode: deny``); ``false`` is the same as omitting it.
    hermes_launched: bool = False
    surface: str | None = None
    voice_context: str | None = None
    interrupted: bool = False
    voice_turn: bool = False
    voice_aside: VoiceAside | None = None
    # Desktop composer presentation, committed per admission (``display_v1``): a hidden widget
    # intent persists ``display_kind=hidden`` (never a user bubble); a large paste's preview is
    # titler input only, never model input.
    display_kind: Literal['hidden'] | None = None
    title_preview: str | None = None
    # ``conclave``: written in Home's Conclave view (``conclave-v1``); the turn and its reply stay there.
    audience: Literal['main', 'conclave'] | None = None
    # Classic CLI per-turn inputs, committed per admission (``cli_turn_v1``): who wrote the turn
    # (memory attribution only), the model-facing text when it differs from the persisted ``text``
    # (voice prefix, model-switch / skills-reload notes) and a one-turn ``/model --once`` override.
    turn_author: CanonicalTurnAuthor | None = None
    api_text: str | None = None
    model_override: CanonicalModelOverride | None = None
    # The submitter answers the clarify tool's whole batch in one ``clarify`` server request (main's
    # batch panel); without it the turn's viewers get one ``clarify.request`` card per question.
    clarify_batch: bool = False
    # Set only for an unchanged, directly typed composer draft. Never recorded in the turn ledger.
    typed_style: bool = False
    # The composer's prompt-enhancement toggle: the helper model may rewrite the prompt before admission.
    enhance: bool = False
    # Deliver a saved outbox entry without acknowledging a turn lost in a previous owner epoch.
    outbox_replay: bool = False


class CanonicalVoiceStopped(Result):
    """A bare stop phrase typed while the session's voice chat is on: the chat ended, nothing was
    admitted (TUI-26)."""

    voice_stopped: Literal[True]


class CanonicalSubmitResult(RootModel):
    """``prompt.submit``: the admission receipt, or ``{voice_stopped: true}``."""

    root: AdmissionStatus | CanonicalVoiceStopped


class CanonicalSteerQueuedParams(CanonicalSessionParams):
    admission_id: str


class CanonicalSteerQueuedResult(AdmissionStatus):
    """``steer-attachments-v1``: an admission's pictures join the running turn with its text.
    ``attachments_queued`` is set only by an older gateway, which steered the text alone."""

    attachments_queued: bool | None = None


class CanonicalReplaceQueuedParams(CanonicalSessionParams):
    """The edited prompt: admitted as a NEW admission (``submission_id``) at the FIFO tail."""

    admission_id: str
    submission_id: str
    text: str
    attachments: list[CanonicalAttachment] | None = None
    display_kind: Literal['hidden'] | None = None
    title_preview: str | None = None


class CanonicalControlParams(CanonicalSessionParams):
    execution_generation: int


class CanonicalInterruptParams(CanonicalControlParams):
    # A person's Stop: the input queued now stays queued until ``prompt.resume_queue`` or their next
    # ``prompt.submit`` (an interrupt that exists to reach the queue, like send-now, omits it).
    hold_queue: bool | None = None


class CanonicalCorrectionParams(CanonicalControlParams):
    text: str
    voice_aside: VoiceAside | None = None


class CanonicalSteerParams(CanonicalCorrectionParams):
    """``session.steer``. ``steer-attachments-v1``: ``attachments`` is ``prompt.submit``'s shape. It is
    saved under ``submission_id`` (generated when omitted) and its pictures join the running turn with the
    text, once. When the turn cannot take them, or they are not pictures, the whole message is the next
    turn: the ack then carries ``attachments_queued: true``.

    ``durable-steer-v1``: a steer with ``submission_id`` is saved under it before the ack, which carries
    ``admission_id`` and ``disposition``. It is safe to retry with the same id (docs/delivery-contract.md)."""

    attachments: list[CanonicalAttachment] | None = None
    submission_id: str | None = None


class CanonicalCorrectionAck(Result):
    status: Literal['queued', 'redirected', 'rejected']
    text: str
    execution_generation: int
    authority_epoch: int
    # Only on a 'rejected' no agent ever saw (none was live): safe to admit as the next prompt. A plain
    # 'rejected' may follow delivery (a Codex steer whose ACK timed out), so clients never re-send it.
    delivered: Literal[False] | None = None
    # steer-attachments-v1: the message and its attachments wait together as the queued admission
    # ``admission_id`` and reach the model when this turn finishes. Absent when they joined this turn.
    attachments_queued: bool | None = None
    admission_id: str | None = None
    # durable-steer-v1: the saved steer joined the running turn, or is queued and runs next (it may
    # still join this turn if its agent was being built).
    disposition: Literal['steered', 'next_turn'] | None = None


class CanonicalCorrectionResult(RootModel):
    """``session.steer`` / ``session.redirect``: the correction verdict, or ``{voice_stopped: true}``
    when the busy-time text was a bare stop phrase that ended the LOCAL voice chat."""

    root: CanonicalCorrectionAck | CanonicalVoiceStopped


class CanonicalApprovalParams(CanonicalControlParams):
    prompt_id: str
    choice: str


class CanonicalEventsParams(CanonicalSessionParams):
    last_sequence: int = 0
    last_seen: int = 0
    replay_epoch: str | None = None


class CanonicalReplayEvent(Result):
    type: str
    session_id: str
    payload: dict[str, JsonValue]
    replay_epoch: str
    seq: int
    authority_epoch: int | None = None
    execution_generation: int | None = None
    admission_id: str | None = None


class CanonicalEventsResult(Result):
    events: list[CanonicalReplayEvent]
    latest_seq: int
    last_sequence: int
    epoch: str
    replay_epoch: str
    truncated: bool
    snapshot_required: bool
    count: int
    open_requests: list[OpenRequestEntry] | None = None


for _name, _params, _result in (
    ('session.create', CanonicalCreateParams, CanonicalSnapshot),
    ('session.resume', CanonicalResumeParams, CanonicalSnapshot),
    ('session.list', CanonicalListParams, CanonicalListResult),
    ('session.interrupt', CanonicalInterruptParams, CanonicalSessionHandle),
    ('session.steer', CanonicalSteerParams, CanonicalCorrectionResult),
    ('session.redirect', CanonicalCorrectionParams, CanonicalCorrectionResult),
    ('session.events.since', CanonicalEventsParams, CanonicalEventsResult),
    ('prompt.submit', CanonicalSubmitParams, CanonicalSubmitResult),
    ('approval.respond', CanonicalApprovalParams, PromptResponseResult),
):
    canonical_method(_name, params=_params, result=_result)

class SessionReadResult(Result):
    session_id: str
    unread: bool


canonical_method('session.read', params=CanonicalSessionParams, result=SessionReadResult,
                 doc="Mark the session read now (its lineage's shared last_read_at watermark).")


class SessionSuggestNextParams(CanonicalSessionParams):
    #: The client's marker for the settled reply it asks about; echoed back so a stale answer is dropped.
    after: str


class SessionSuggestNextResult(Result):
    session_id: str
    after: str
    #: One short line in the person's voice, or null when nothing is predictable or the helper is unavailable.
    suggestion: str | None


canonical_method('session.suggest_next', params=SessionSuggestNextParams, result=SessionSuggestNextResult,
                 doc="A short predicted next prompt from the last exchange only (one bounded helper call). "
                     "Nothing is stored or sent to the agent.")


class SessionSetProjectParams(CanonicalSessionParams):
    #: null detaches. Either way the choice is manual and project detection never changes it.
    project_id: str | None


class SessionSetProjectResult(Result):
    session_id: str
    project: SessionProjectBadge | None = None


canonical_method('session.set_project', params=SessionSetProjectParams, result=SessionSetProjectResult,
                 doc="Put the session in a project (or none) by hand; automatic detection never overrides it.")


class CanonicalArchiveParams(CanonicalSessionParams):
    #: False restores the chat to the default list.
    archived: bool = True


class CanonicalArchiveResult(Result):
    archived: bool
    session_key: str


canonical_method('session.archive', params=CanonicalArchiveParams, result=CanonicalArchiveResult,
                 doc="Archive (or restore) the session and its lineage: the sidebar mutation, at the current revision.")

canonical_method('prompt.steer_queued', params=CanonicalSteerQueuedParams, result=CanonicalSteerQueuedResult,
                 doc="Hand a still-queued admission's text to the running turn's agent as a steer. "
                     "The admission reads 'started' with that turn (pending snapshots mark it "
                     "'steering') and never runs on its own; it settles terminal 'steered' when the "
                     "turn completes with its text, else 'interrupted' (its completion frame says "
                     "'cancelled', as an interrupted turn's does); a text the turn never consumed "
                     "goes back to its queue place. Pictures join with the text; an admission with "
                     "other attachments is refused and stays queued. "
                     "Refusals: admission_started, session_idle, steer_unavailable (no agent to take "
                     "it: the admission stays queued), unsupported_control, not_found.")
canonical_method('prompt.resume_queue', params=CanonicalSessionParams, result=CanonicalSessionHandle,
                 doc="Release the queued input a Stop held (session.interrupt hold_queue) and let the "
                     "FIFO run. A no-op when nothing is held.")
canonical_method('prompt.replace_queued', params=CanonicalReplaceQueuedParams, result=AdmissionStatus,
                 doc="Cancel a still-queued admission and admit the edited prompt as a new admission "
                     "at the back of the FIFO, in one write bound to the replaced admission. "
                     "Refusals: admission_started, admission_conflict (the submission_id replaced "
                     "another admission), queue_full, unsupported_control, not_found.")


class SessionWorktree(Result):
    """One checkout a lane of the conversation worked in (``agent/session_worktrees.py``)."""

    path: str
    #: The branch checked out there now; None when HEAD is detached.
    branch: str | None = None
    #: The main checkout ``path`` is a linked worktree of (``path`` itself for a main checkout).
    repo: str
    #: The delegated child that worked there; None for the conversation itself.
    subagent_id: str | None = None
    goal: str | None = None


class SessionWorktreesResult(Result):
    worktrees: list[SessionWorktree] = Field(default_factory=list)


canonical_method("session.worktrees", params=CanonicalSessionParams, result=SessionWorktreesResult,
                 doc="The git checkouts this conversation and its subagents ran commands or edited files in, one row per "
                     "(folder, lane); folders that no longer exist are omitted.")


class CanonicalPollActivityParams(ProfileParams):
    session_ids: list[str] = Field(default_factory=list)
    git_paths: list[str] = Field(default_factory=list)
    include_active_list: bool = True
    current_session_id: str | None = None
    if_none_match: str | None = None


class CanonicalPollActivityResult(Result):
    etag: str
    not_modified: bool | None = None
    sessions: dict[str, dict[str, JsonValue]] | None = None
    git: dict[str, JsonValue] | None = None
    active_sessions: list[dict[str, JsonValue]] | None = None


canonical_method("session.poll_activity", params=CanonicalPollActivityParams, result=CanonicalPollActivityResult,
                 doc="Batched conditional idle-activity poll (compact-wire-v2): returns per-session subagents, "
                     "processes, liveness activity, git repo status, and active_sessions or not_modified on ETag match.")


class ActiveChatsParams(ProfileParams):
    pass


class ActiveChatParams(ProfileParams):
    session_id: str


class ActiveChatsResult(Result):
    # Increments with every change of the stored list (``state_meta`` ``active_chats.v1``).
    revision: int
    # Newest first; picker rows, each with ``active_since``.
    sessions: list[CanonicalSessionListRow]
    # Chats a person closed on any client and nobody opened since: a client showing one closes it.
    # Chats that left the list by being archived or deleted are not named. Absent on older gateways.
    closed: list[str] = []


class ActiveChatAddResult(ActiveChatsResult):
    added: bool


class ActiveChatRemoveResult(ActiveChatsResult):
    removed: bool
    # An empty chat nobody used is deleted instead of closed.
    deleted: bool
    # ``continues``: a running turn finishes in the background; the chat stays in history.
    turn: Literal['continues', 'none']


canonical_method('session.active_chats', params=ActiveChatsParams, result=ActiveChatsResult,
                 doc="The profile's shared Active list (every client sees the same one; survives a restart).")
canonical_method('session.active_chats.add', params=ActiveChatParams, result=ActiveChatAddResult,
                 doc="Open a chat in Active on every client (first in the list); pushes active_chats.changed.")
canonical_method('session.active_chats.remove', params=ActiveChatParams, result=ActiveChatRemoveResult,
                 doc="Close a chat on every client; an empty never-used chat is deleted. Pushes active_chats.changed.")


class ActiveChatsChangedPayload(Payload):
    """The whole Active list after a change, pushed to every client of the profile within the change."""

    revision: int
    sessions: list[CanonicalSessionListRow]
    # As in ``ActiveChatsResult``.
    closed: list[str] = []
    # The profile the list belongs to: a host-scoped socket also hears its sibling profiles.
    profile_id: str
    profile: str | None = None


class SessionLatestPayload(Payload):
    """A running chat's newest action, for its row's one line (at most once a second per chat)."""

    session_id: str
    latest: str
    latest_kind: Literal['action', 'assistant', 'user']
    at: float


event("active_chats.changed", ActiveChatsChangedPayload,
      doc="The shared Active list changed (opened, closed, deleted); replace the local copy with sessions.")
event("session.latest", SessionLatestPayload,
      doc="A running chat's current action for its row's preview line; profile-wide, not only to subscribers.")


class RetryWithParams(ProfileParams):
    session_id: str
    # A fork subscription route from error_surface.alternatives (claude-max, claude-1, fork-openai, …).
    route: str
    # Omitted: the route's preferred verified model.
    model: str | None = None
    # Idempotency key: a repeat answers the admission already made (``replayed: true``).
    request_id: str
    # A held cold send (error_surface.kind compaction_held): ``send`` sends it uncompacted, ``compact``
    # tries compacting again. The chat keeps its route; ``route`` names it.
    cold_compaction: Literal["send", "compact"] | None = None


class RetryWithResult(Result):
    model_config = Result.model_config | {"extra": "allow"}
    session_id: str
    route: str
    model: str | None = None
    admission_id: str | None = None
    status: str | None = None
    replayed: bool | None = None


canonical_method('prompt.retry_with', params=RetryWithParams, result=RetryWithResult,
                 doc="Send the chat's failed prompt again on another subscription: switch model, rewind, resubmit.")


class RoutinesSnapshotParams(ProfileParams):
    pass


class RoutinesSnapshotResult(Result):
    """``cron/routines.py`` snapshot: ``routines`` (needs-you first; each row has ``schedule_text`` and
    ``needs_you: {kind: failed|review|approval|question|ask, reason, at, session_id?} | null``), ``items`` and
    ``needs_you_count``. Rows keep the dashboard's other fields (``state``, ``next_at``, ``last_at``,
    ``last_result``, ``why``, ``history``, …). With ``routine_repair``: ``name`` is the plain title,
    ``slug`` the internal name, ``about`` one line, ``repair`` the self-repair card, and an ``ask`` need
    carries ``subject``, ``body``, ``key``, ``actions`` and ``note``."""

    model_config = Result.model_config | {"extra": "allow"}
    routines: list[dict[str, JsonValue]]
    items: list[dict[str, JsonValue]]
    needs_you_count: int


class RoutinesActionParams(ProfileParams):
    # pause, resume, run, edit (value: the new schedule), keep, notify, lifetime, dismiss, care, budget, undo;
    # with routine_repair: repair (on | off | now) and ask (value: the ask's key, marks it done).
    action: str
    id: str
    value: str | None = None


class RoutineChatParams(ProfileParams):
    # A routine row's id.
    id: str


class RoutineChatResult(Result):
    session_id: str
    created: bool


class ClientPresenceParams(ProfileParams):
    # True while this client is in front of the person (app active / window focused).
    foreground: bool


class ClientPresenceResult(Result):
    foreground: bool


class PushRegisterParams(ProfileParams):
    # The APNs device token in lowercase hex, and which Apple service issued it (a development build: sandbox).
    token: str
    environment: Literal['sandbox', 'production']


class PushUnregisterParams(ProfileParams):
    token: str


class PushActivityParams(ProfileParams):
    # The running Live Activity's own push token. ``ended``: it is gone, stop updating it.
    token: str
    environment: Literal['sandbox', 'production']
    ended: bool = False


class PushRegisterResult(Result):
    # False when this gateway has no APNs key: the app keeps to its own local notifications.
    registered: bool


class RoutineNeedsYouPayload(Payload):
    """A routine newly needs the person (pushed once per need to every socket of the profile)."""

    routine_id: str
    # The notification's title and text: plain words (``cron/plain_notice.py``).
    name: str
    kind: Literal['failed', 'review', 'approval', 'question', 'ask']
    reason: str
    at: str | float | None = None
    session_id: str | None = None
    needs_you_count: int
    # routine_repair: the routine's plain title, the notice as subject + body, and an ask's key and buttons.
    title: str | None = None
    subject: str | None = None
    body: str | None = None
    key: str | None = None
    actions: list[dict[str, JsonValue]] = []


canonical_method('routines.snapshot', params=RoutinesSnapshotParams, result=RoutinesSnapshotResult,
                 doc="Everything a Routines list and detail need in one read, with live needs-you state.")
canonical_method('routines.action', params=RoutinesActionParams, result=RoutinesSnapshotResult,
                 doc="Run a routine action (pause, resume, run, edit, keep, notify, dismiss, …); answers the snapshot.")
canonical_method('routines.chat.resolve', params=RoutineChatParams, result=RoutineChatResult,
                 doc="The routine's own ongoing chat, created on first use. Never listed as a chat; open it from the routine.")
canonical_method('client.presence', params=ClientPresenceParams, result=ClientPresenceResult,
                 doc="Whether this client is in the foreground; with none in front, routine needs reach the phone.")
canonical_method('push.register', params=PushRegisterParams, result=PushRegisterResult,
                 doc="Send this iPhone routine alerts through Apple push, also while the app is closed.")
canonical_method('push.unregister', params=PushUnregisterParams, result=PushRegisterResult,
                 doc="Stop sending this iPhone routine alerts (sign-out).")
canonical_method('push.activity', params=PushActivityParams, result=PushRegisterResult,
                 doc="Keep this iPhone's Live Activity of all work up to date through Apple push, also while the app is closed.")
event("routines.needs_you", RoutineNeedsYouPayload,
      doc="A routine newly needs the person (an ask, a failure nobody is fixing, a review, an approval or a question); refetch routines.")


class VoiceLiveDefaultParams(ProfileParams):
    pass


class VoiceLiveDefaultResult(Result):
    # The engine one click tries first (chatgpt-live, gpt-live, grok-live, gemini-live, elevenlabs-live).
    engine: str
    label: str
    # settings (voice.chat_mode pins it), last_used (the last call that started), or default.
    source: Literal['settings', 'last_used', 'default']
    # Every engine in the order a call that names none tries them.
    fallbacks: list[str]


canonical_method('voice.live_default', params=VoiceLiveDefaultParams, result=VoiceLiveDefaultResult,
                 doc="The live voice engine one click tries first; open with auto_engine: true to let the gateway pick.")


class MediaInputModesParams(ProfileParams):
    session_id: str


class MediaInputModesResult(Result):
    # native: the model hears/sees the clip itself; text: it gets the file path (and may use a tool).
    audio: Literal['native', 'text']
    video: Literal['native', 'text']
    # api.openai.com GPT-6.3 Astra reads the video file itself; elsewhere native video = sampled frames + soundtrack.
    video_read: bool
    model: str | None = None
    provider: str | None = None


canonical_method('media.input_modes', params=MediaInputModesParams, result=MediaInputModesResult,
                 doc="Whether this chat's model takes attached audio/video natively (ask before sending).")
