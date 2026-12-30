"""The machines agents work on, and the person's controls over them (``plugins/compute-scheduler/fleet.py``)."""
from typing import Literal

from .base import Result
from .common import ProfileParams
from .registry import canonical_method


class ComputeLoad(Result):
    # 1.0: as many busy processes as cores. It can be higher.
    cpu: float
    # Share in use, 0 to 1.
    ram: float
    disk_free_gb: float
    gpu_busy: bool | None = None


class ComputeAgents(Result):
    running: int
    limit: int


class ComputeOverride(Result):
    """What the person said about this machine. It outranks the weekly hours; ``until`` null: until further notice."""
    available: bool
    until: float | None = None
    who: str
    words: str
    at: float


class ComputePause(Result):
    who: str
    at: float


class ComputeHold(Result):
    """One piece of work has the machine to itself. ``start`` null: it still waits for the rest to finish there."""
    id: str
    title: str
    owner: str | None = None
    start: float | None = None
    end: float | None = None


class ComputeWork(Result):
    id: str
    kind: Literal['job', 'agent', 'tools', 'lane']
    title: str
    # The session it belongs to.
    owner: str | None = None
    state: Literal['reserved', 'running', 'paused']
    started: float | None = None


class ComputeHost(Result):
    name: str
    label: str
    state: Literal['open', 'full', 'held', 'in_use', 'closed', 'paused', 'down']
    # One sentence, ready to show.
    why: str
    reported_at: float | None = None
    load: ComputeLoad | None = None
    agents: ComputeAgents
    hours: str
    # Epoch seconds. Both null: always open, or never.
    open_until: float | None = None
    opens_at: float | None = None
    override: ComputeOverride | None = None
    paused: ComputePause | None = None
    hold: ComputeHold | None = None
    work: list[ComputeWork]


class ComputeWaiting(Result):
    id: str
    kind: Literal['job', 'agent', 'tools', 'lane']
    title: str
    owner: str | None = None
    why: str
    since: float
    # Each machine's own reason.
    hosts: dict[str, str]


class ComputeFleetParams(ProfileParams):
    pass


class ComputeControlParams(ProfileParams):
    host: str
    do: Literal['pause', 'resume', 'end_override', 'release_hold']


class ComputeFleetResult(Result):
    at: float
    hosts: list[ComputeHost]
    waiting: list[ComputeWaiting]


canonical_method('compute.fleet', params=ComputeFleetParams, result=ComputeFleetResult,
                 doc='Every machine agents can work on: its state and why, its load, and what runs or waits.')
canonical_method('compute.control', params=ComputeControlParams, result=ComputeFleetResult,
                 doc='Pause or resume new work on a machine, end what was said about it, or end an exclusive hold.')
