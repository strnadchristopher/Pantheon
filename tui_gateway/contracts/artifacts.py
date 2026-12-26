"""What threads made: images, web apps, reports and other files (``gateway/artifacts.py``)."""
from typing import Literal

from .base import Result
from .common import ProfileParams
from .registry import canonical_method

ArtifactKind = Literal['image', 'web_app', 'report', 'file']


class Artifact(Result):
    id: str
    kind: ArtifactKind
    title: str
    # The thread that made it, and that thread's title.
    session_id: str
    thread: str
    # A file on the gateway's machine (read it through ``/api/fs`` with ``session_id``), or an http(s) URL.
    path: str
    size: int | None = None
    # Epoch seconds.
    created_at: float


class ArtifactsListParams(ProfileParams):
    kind: ArtifactKind | None = None
    # Only this thread's.
    session_id: str | None = None
    # Only those whose title, or whose thread's title, holds this text.
    query: str | None = None
    # Only artifacts after this one (a page's ``next``).
    before: str | None = None


class ArtifactsListResult(Result):
    artifacts: list[Artifact]
    # How many there are of each kind for this thread and text, whichever kind was asked for. A kind with none is absent.
    counts: dict[str, int]
    next: str | None = None
    # New deliveries are being recorded; read again for the rest.
    indexing: bool


canonical_method('artifacts.list', params=ArtifactsListParams, result=ArtifactsListResult,
                 doc='What threads made, newest first: images, web apps, reports and other files.')
