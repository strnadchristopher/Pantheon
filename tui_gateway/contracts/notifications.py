"""What notifies the person (``notifications`` in ``gateway.ready`` ``features``): docs/notifications-contract.md."""
from typing import Literal

from pydantic import Field

from .base import Payload, Result
from .common import ProfileParams
from .registry import canonical_method, event


class NotificationAnswer(Result):
    id: Literal['yes', 'no']
    label: str


class Notification(Result):
    # One event, one id, on every device and across gateway restarts.
    id: str = Field(max_length=64)
    kind: Literal['needs_you', 'done']
    session_id: str | None
    routine_id: str | None
    session_name: str = Field(max_length=60)
    # Shown before ``session_name``: Project / Agent / Thread. Null outside a project or without an agent.
    project_name: str | None = None
    agent_name: str | None = None
    title: str
    # Whole sentences, shown as sent.
    body: str = Field(max_length=140)
    # Empty, or exactly yes and no.
    answers: list[NotificationAnswer] = Field(max_length=2)
    created_at: float
    state: Literal['open', 'cleared']
    cleared_reason: Literal['answered', 'opened', 'dismissed', 'resolved', 'expired', 'superseded'] | None


class NotificationChangedPayload(Payload):
    notification: Notification


class NotificationListParams(ProfileParams):
    pass


class NotificationListResult(Result):
    notifications: list[Notification]


class NotificationAnswerParams(ProfileParams):
    id: str = Field(min_length=1, max_length=64)
    answer: Literal['yes', 'no']
    # One per tap; every retry of that tap reuses it.
    request_id: str = Field(min_length=1, max_length=200)


class NotificationAnswerResult(Result):
    # already_answered / expired: nothing was done, and ``message`` says so.
    outcome: Literal['accepted', 'already_answered', 'expired']
    message: str
    notification: Notification | None


class NotificationClearParams(ProfileParams):
    ids: list[str] = Field(max_length=200)
    reason: Literal['opened', 'dismissed']


class NotificationClearResult(Result):
    cleared: int


canonical_method('notifications.list', params=NotificationListParams, result=NotificationListResult,
                 doc='Every open notification, newest first: read after connecting and on return to the front.')
canonical_method('notifications.answer', params=NotificationAnswerParams, result=NotificationAnswerResult,
                 doc='Answer yes or no to the exact question a notification is about; repeating is safe.')
canonical_method('notifications.clear', params=NotificationClearParams, result=NotificationClearResult,
                 doc='Clear notifications on every device (opened or dismissed); answers nothing.')
event('notification.changed', NotificationChangedPayload,
      doc='The whole notification: open means show it, cleared means remove it. The only event that notifies.')
