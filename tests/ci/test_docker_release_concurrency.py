"""Reusable release Docker calls must not evict another claim's pending work."""
from pathlib import Path

import pytest
from ruamel.yaml import YAML

from tests.ci import _gha_expr as gha

DOCKER = Path(__file__).resolve().parents[2] / ".github/workflows/docker.yml"


def concurrency(*, run, phase="", event="workflow_dispatch", ref="refs/heads/main", pr=""):
    config = YAML(typ="base").load(DOCKER.read_text(encoding="utf-8"))["concurrency"]
    context = {"github": {"run_id": run, "ref": ref, "event_name": event,
                          "event": {"pull_request": {"number": pr}}},
               "inputs": {"release-phase": phase}}
    return gha.render(config["group"], context), gha.truthy(gha.render(config["cancel-in-progress"], context))


def test_release_calls_are_isolated_by_caller_run_and_phase():
    calls = [concurrency(run=run, phase=phase) for run in (101, 102)
             for phase in ("test", "publish")]
    assert len({group for group, _ in calls}) == len(calls)
    assert not any(cancel for _, cancel in calls)


@pytest.mark.parametrize("event,pr,cancel", [("push", "", False), ("pull_request", 42, True)])
def test_standalone_calls_keep_ref_or_pr_scoped_concurrency(event, pr, cancel):
    first = concurrency(run=101, event=event, pr=pr)
    second = concurrency(run=102, event=event, pr=pr)
    assert first == second
    assert first == (f"docker-{pr or 'refs/heads/main'}-standalone", cancel)
