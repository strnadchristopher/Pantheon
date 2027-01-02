"""Native Projects on the canonical session authority."""
from typing import Literal

from pydantic import Field

from .base import Params, Result
from .common import ProfileParams, WaitingOn
from .registry import canonical_method

PrMode = Literal['inherit', 'on', 'off']


class BoardPullRequest(Result):
    number: int
    url: str
    repo: str
    base: str
    head_sha: str
    mergeable: bool
    detail: str


class BoardAttachment(Result):
    #: A file a To Do card carries to its chat when the task starts.
    id: str
    name: str
    kind: Literal['image', 'media', 'file']
    size: int


class ProjectCard(Result):
    id: str
    project_id: str
    session_id: str | None
    title: str
    #: Who named the card's chat: ``user`` is a title the person typed, which nothing else overwrites. Null
    #: without a chat, or for a title from before titles kept their source.
    title_source: Literal['derived', 'llm', 'agent', 'user'] | None = None
    #: The bigger goal the work serves. In Progress cards of one project with the same goal are listed
    #: under one heading; the same text in another project is another goal.
    goal: str | None = None
    #: The agent who owns the card's thread, never part of ``title``; null on threads from before names.
    agent_name: str | None = None
    body: str
    status: Literal['todo', 'triage', 'running', 'needs_you', 'pr_open', 'done']
    revision: int
    detail: str | None = None
    model: str | None = None
    #: In Progress only: the chat's most recent step (a tool it ran), read when the board is listed. Never
    #: stored, so it never moves the card's revision.
    activity: str | None = None
    pr: BoardPullRequest | None = None
    #: Needs You only, read when the board is listed like ``activity``: what kind of wait it is.
    waiting_on: WaitingOn | None = None
    # Epoch seconds; null on cards made before the board kept time.
    created_at: int | None = None
    moved_at: int | None = None
    dismissed_at: int | None = None
    attachments: list[BoardAttachment] = []


class BoardProjectParams(ProfileParams):
    project_id: str


class ManagerResolveParams(ProfileParams):
    project_id: str = Field(min_length=1, max_length=200, pattern=r'\S')


class ManagerResolveResult(Result):
    session_id: str
    #: The project's manager, named once and for good.
    manager_name: str | None = None
    created: bool


class HomeProjectNote(Result):
    project: str = Field(max_length=160)
    name: str = Field(max_length=200)
    manager_session: str = Field(max_length=160)
    kind: Literal['reply', 'needs_you', 'finished']
    line: str = Field(max_length=2000)  # an ask for the person is noted whole
    # The thread the note is about, when there is one: its message links to this session.
    session: str | None = Field(default=None, max_length=160)
    title: str | None = Field(default=None, max_length=200)
    agent_name: str | None = None


class HomeOverviewParams(Params):
    pass


class HomeProjectCounts(Result):
    needs_you: int
    running: int
    pr_open: int
    todo: int


class HomeProjectNeed(Result):
    card: str = Field(max_length=160)
    session: str | None
    title: str = Field(max_length=80)
    agent_name: str | None = None
    detail: str = Field(max_length=160)
    waiting_on: WaitingOn | None = None


class HomeProjectOverview(Result):
    id: str
    name: str = Field(max_length=200)
    manager_session: str | None
    manager_name: str | None = None
    counts: HomeProjectCounts
    needs: list[HomeProjectNeed] = Field(max_length=3)


class HomeOverviewThread(Result):
    session: str
    title: str = Field(max_length=80)
    agent_name: str | None = None
    phase: Literal['started', 'blocked', 'stalled']
    activity: str = Field(default='', max_length=120)
    detail: str = Field(default='', max_length=160)
    waiting_on: WaitingOn | None = None


class HomeOverviewResult(Result):
    projects: list[HomeProjectOverview] = Field(max_length=50)
    threads: list[HomeOverviewThread] = Field(max_length=50)


class BoardListResult(Result):
    cards: list[ProjectCard]


class BoardCardResult(Result):
    card: ProjectCard


class BoardSaveParams(BoardProjectParams):
    id: str
    body: str
    revision: int = 0


class BoardAttachParams(BoardProjectParams):
    id: str
    name: str
    content_base64: str


class BoardDetachParams(BoardProjectParams):
    id: str
    attachment_id: str


class BoardDeleteParams(BoardProjectParams):
    id: str


class BoardDeleteResult(Result):
    # False when the card was already gone: a retried delete is not an error.
    deleted: bool


class BoardActParams(BoardProjectParams):
    id: str
    revision: int
    action: Literal['triage', 'shelve', 'retry', 'reopen', 'merge', 'dismiss', 'complete']
    expected_head_sha: str = ''
    expected_base: str = ''
    # Triage only: the person's model pick. Empty keeps automatic routing.
    model: str = ''
    provider: str = ''


class BoardSettingsParams(ProfileParams):
    project_id: str = ''


class BoardConfigureParams(BoardSettingsParams):
    repo: str = ''
    base_branch: str = ''
    pr_mode: PrMode = 'inherit'
    # One line the agent is told to run before a pull request; the gateway never runs it.
    quick_check: str = ''
    open_prs: bool = True


class BoardSettings(Result):
    open_prs: bool
    repo: str
    base_branch: str
    pr_mode: PrMode
    quick_check: str


canonical_method('projects.board.list', params=BoardProjectParams, result=BoardListResult)
canonical_method('projects.board.save', params=BoardSaveParams, result=BoardCardResult)
canonical_method('projects.board.act', params=BoardActParams, result=BoardCardResult)
canonical_method('projects.board.attach', params=BoardAttachParams, result=BoardCardResult,
                 doc='Add a file to a To Do card. Starting the task gives it to the chat.')
canonical_method('projects.board.detach', params=BoardDetachParams, result=BoardCardResult,
                 doc='Remove a file from a To Do card.')
canonical_method('projects.board.delete', params=BoardDeleteParams, result=BoardDeleteResult,
                 doc='Delete a To Do card. A chat it was linked to is kept.')
canonical_method('projects.board.settings', params=BoardSettingsParams, result=BoardSettings)
canonical_method('projects.board.configure', params=BoardConfigureParams, result=BoardSettings)
canonical_method('projects.manager.resolve', params=ManagerResolveParams, result=ManagerResolveResult)
canonical_method('home.overview', params=HomeOverviewParams, result=HomeOverviewResult)
