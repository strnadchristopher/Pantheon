import pytest

from cron.execution_state import ExecutionStatus as Status, execution_sources, transition_execution


@pytest.mark.parametrize(("source", "targets"), [
    (Status.CLAIMED, {Status.RUNNING, Status.FAILED, Status.COMPLETED, Status.CANCELLED, Status.UNKNOWN}),
    (Status.RUNNING, {Status.FAILED, Status.COMPLETED, Status.CANCELLED, Status.UNKNOWN}),
    (Status.UNKNOWN, {Status.FAILED, Status.COMPLETED}),
    (Status.FAILED, set()),
    (Status.COMPLETED, set()),
    (Status.CANCELLED, set()),
    (Status.MISSED, set()),
])
def test_cron_transition_and_sql_guards_have_the_same_legal_sources(source, targets):
    for target in Status:
        if target in targets:
            assert transition_execution(source, target) is target
            assert source in execution_sources(target)
        else:
            with pytest.raises(ValueError, match=f"{source} -> {target}"):
                transition_execution(source, target)
            assert source not in execution_sources(target)
