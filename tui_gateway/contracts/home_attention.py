"""Oracle's attention list (``home_attention`` in ``gateway.ready`` ``features``).

One read (``home.attention``) answers every session that needs the person, is working, or recently
finished, grouped Needs You / In Progress / Done and, inside each group, by project. A change is pushed
as ``home.attention.changed`` to every client of the profile; a running row's live line rides
``session.latest``. Folding a group and dismissing Done rows are stored by the gateway, so every client
and a restart see them. Approvals and clarify questions are answered with ``home.attention.answer``
(the session's own controls); a pull request merges, and a finished card is marked done, through
``projects.board.act``.
"""
from typing import Literal

from pydantic import Field

from .base import Payload, Result
from .common import ProfileParams, WaitingOn
from .registry import canonical_method, event

#: The feed's caps, which ``gateway/session_home_attention.py`` cuts to: one row past its cap fails the whole
#: list. An ask, and the command it is about, is sent whole; every other line is one line.
LINE_MAX = 240
ASK_MAX = 4000
CHOICE_MAX = 200


class AttentionParams(ProfileParams):
    # The ``revision`` of the copy the client holds: an unchanged feed answers ``not_modified``.
    if_none_match: str = ''


class AttentionChoice(Result):
    id: str
    label: str = Field(max_length=CHOICE_MAX)


class AttentionPullRequest(Result):
    number: int | None
    url: str
    repo: str
    base: str
    head_sha: str
    mergeable: bool
    checks: Literal['passing', 'failing', 'pending', 'none', 'unknown']
    detail: str = Field(max_length=160)


class AttentionAsk(Result):
    # approval / clarify: answer with home.attention.answer; merge: projects.board.act merge;
    # review: a finished card waits to be read (projects.board.act complete marks it done);
    # answer: the session waits for a reply only its chat can give.
    kind: Literal['approval', 'clarify', 'merge', 'review', 'answer']
    session_id: str | None
    choices: list[AttentionChoice] = Field(max_length=8)
    prompt_id: str = ''
    execution_generation: int | None = None
    command: str = Field(default='', max_length=ASK_MAX)
    multi_select: bool = False
    free_text: bool = False
    pr: AttentionPullRequest | None = None


class AttentionReview(Result):
    # artifact: a file the session wrote (open the artifacts panel on it); pr: the pull request's page.
    kind: Literal['artifact', 'pr']
    target: str = Field(max_length=1024)
    label: str = Field(max_length=120)


class AttentionCard(Result):
    project_id: str
    id: str
    revision: int
    status: str


class AttentionRow(Result):
    # Stable across reads: the session id, or ``card:<id>`` for a card without one.
    key: str
    session_id: str | None
    title: str = Field(max_length=120)
    agent_name: str | None = None
    kind: Literal['task', 'manager', 'thread', 'chat']
    state: Literal['needs_you', 'running', 'done']
    project_id: str | None
    # Needs You: the ask, whole (up to ``ASK_MAX``); In Progress: the current step; Done: the outcome, both
    # one plain line (``LINE_MAX``).
    line: str = Field(max_length=ASK_MAX)
    line_kind: Literal['status', 'ask', 'action', 'thinking', 'stalled', 'summary']
    # When the row entered its state (epoch seconds): elapsed time, and what a dismissal covers.
    since: float
    ask: AttentionAsk | None
    review: AttentionReview | None
    card: AttentionCard | None
    dismissible: bool
    # The card's stored goal, or null for work that stands alone. Clients group by it inside In Progress
    # only, on (project_id, goal): the same text in two projects gets two headings.
    # A heading's state and count cover only the rows under it, so finished or unmerged work never
    # speaks for a goal, and a row waiting on the person shows that in Needs You.
    goal: str | None = Field(default=None, max_length=60)
    # Needs You only: what kind of wait it is; null for finished work to read or merge.
    waiting_on: WaitingOn | None = None


class AttentionProject(Result):
    # ``<group>:<project id>`` (empty id: sessions outside projects); fold with home.attention.fold.
    key: str
    project_id: str | None
    name: str = Field(max_length=200)
    count: int
    collapsed: bool
    rows: list[AttentionRow]


class AttentionGroup(Result):
    key: Literal['needs_you', 'running', 'done']
    label: str
    count: int
    collapsed: bool
    projects: list[AttentionProject]


class AttentionResult(Result):
    revision: str
    groups: list[AttentionGroup] = Field(max_length=3)
    not_modified: bool = False


class AttentionDismissRow(Result):
    key: str = Field(min_length=1, max_length=200)
    since: float


class AttentionDismissParams(ProfileParams):
    # Each Done row's key and the ``since`` it showed: it stays hidden until it finishes again.
    rows: list[AttentionDismissRow] = Field(min_length=1, max_length=200)


class AttentionDismissResult(Result):
    dismissed: int


class AttentionFoldParams(ProfileParams):
    key: str = Field(min_length=1, max_length=200)
    collapsed: bool


class AttentionFoldResult(Result):
    key: str
    collapsed: bool


class AttentionAnswerParams(ProfileParams):
    session_id: str
    execution_generation: int
    prompt_id: str
    kind: Literal['approval', 'clarify']
    # approval: one of the ask's choice ids; clarify: the answer text (empty skips).
    choice: str = ''
    answer: str = Field(default='', max_length=16384)


class AttentionAnswerResult(Result):
    status: Literal['resolved', 'already_resolved']
    prompt_id: str | None


class AttentionChangedPayload(Payload):
    profile_id: str
    at: float


class ApprovalMissedParams(ProfileParams):
    session_id: str
    prompt_id: str
    # ask_again: the agent is told, as the person, to request the approval again; dismiss: let it go.
    action: Literal['ask_again', 'dismiss']


class ApprovalMissedResult(Result):
    status: Literal['asked', 'dismissed', 'already_handled']


canonical_method('home.attention', params=AttentionParams, result=AttentionResult,
                 doc="Every session that needs the person, is working, or recently finished, for Oracle's panel.")
canonical_method('home.attention.dismiss', params=AttentionDismissParams, result=AttentionDismissResult,
                 doc='Hide Done rows on every client until they finish again.')
canonical_method('home.attention.fold', params=AttentionFoldParams, result=AttentionFoldResult,
                 doc='Fold or open a group or a project inside one, on every client.')
canonical_method('home.attention.answer', params=AttentionAnswerParams, result=AttentionAnswerResult,
                 doc="Answer a session's parked approval or question from the attention list; repeating is safe.")
canonical_method('approval.missed', params=ApprovalMissedParams, result=ApprovalMissedResult,
                 doc='Settle an approval that timed out with nobody answering; repeating is safe.')
event('home.attention.changed', AttentionChangedPayload,
      doc='The attention list may have changed: read home.attention again (at most once a second).')
