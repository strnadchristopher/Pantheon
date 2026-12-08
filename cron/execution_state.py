"""Status transitions for an attempt in the cron execution ledger."""

from enum import StrEnum


class ExecutionStatus(StrEnum):
    CLAIMED = "claimed"
    RUNNING = "running"
    COMPLETED = "completed"
    FAILED = "failed"
    UNKNOWN = "unknown"
    CANCELLED = "cancelled"
    MISSED = "missed"


_SETTLEMENTS = frozenset({
    ExecutionStatus.COMPLETED, ExecutionStatus.FAILED,
    ExecutionStatus.UNKNOWN, ExecutionStatus.CANCELLED,
})


_TRANSITIONS = {
    ExecutionStatus.CLAIMED: _SETTLEMENTS | {ExecutionStatus.RUNNING},
    ExecutionStatus.RUNNING: _SETTLEMENTS,
    ExecutionStatus.UNKNOWN: frozenset({ExecutionStatus.COMPLETED, ExecutionStatus.FAILED}),
    ExecutionStatus.COMPLETED: frozenset(),
    ExecutionStatus.FAILED: frozenset(),
    ExecutionStatus.CANCELLED: frozenset(),
    ExecutionStatus.MISSED: frozenset(),
}


def transition_execution(current: ExecutionStatus, target: ExecutionStatus) -> ExecutionStatus:
    if target not in _TRANSITIONS[current]:
        raise ValueError(f"Invalid cron execution transition: {current} -> {target}")
    return target


def execution_sources(target: ExecutionStatus) -> tuple[ExecutionStatus, ...]:
    """Legal source states for a SQL compare-and-set, before its operation-specific fences."""
    return tuple(current for current, targets in _TRANSITIONS.items() if target in targets)
