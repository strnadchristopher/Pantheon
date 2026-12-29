"""One action restarts the backend or switches it to the newest staged build, and names both builds."""
from __future__ import annotations

import asyncio
import json
import os
from types import SimpleNamespace

import pytest

from hermes_cli import fork_runtime_release as release
from hermes_cli import fork_runtime_update as update
from hermes_cli import gateway_restart_now as now
from hermes_cli.web_routers import actions

OLD, SELECTED, NEW = "a" * 40, "b" * 40, "c" * 40


@pytest.fixture
def store(tmp_path, monkeypatch):
    """OLD runs, SELECTED is selected, NEW was staged last without being selected."""
    for age, build in enumerate((NEW, SELECTED, OLD)):
        receipt = tmp_path / "releases" / build / "verified.json"
        receipt.parent.mkdir(parents=True)
        receipt.write_text(json.dumps({"build": build, "commit": build}))
        os.utime(receipt, (1000 - age, 1000 - age))
    state = {"running": OLD, "selected": SELECTED, "started": []}
    monkeypatch.setattr(release, "release_root", lambda: tmp_path)
    monkeypatch.setattr(release, "_running_gateway_identity", lambda: {"sha": state["running"]})
    monkeypatch.setattr(release, "activate", lambda _root, build: state.update(selected=build))
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    monkeypatch.setattr(update, "_spawn", lambda _root, action, name, build, _run: state["started"].append((action, name, build)))
    return state


def test_a_switch_takes_the_newest_staged_build_even_when_an_older_one_is_selected(store, tmp_path):
    answer = update.start_switch()
    assert (answer["ok"], answer["before"], answer["build"]) == (True, OLD, NEW)
    assert store["selected"] == NEW and store["started"] == [("cutover", "beta", NEW)]
    assert update.read_job(tmp_path)["force"] is True


def test_nothing_newer_or_no_services_starts_nothing(store, monkeypatch):
    monkeypatch.setattr(update, "cutover_problem", lambda: "No services here.")
    assert update.start_switch()["message"] == "No services here."
    store["running"] = NEW
    assert update.start_switch()["current"] is True
    assert store["started"] == [] and store["selected"] == SELECTED


@pytest.mark.parametrize(("latest", "running", "action", "build"), [
    (True, OLD, "switch", NEW), (True, NEW, "restart", NEW), (False, OLD, "restart", OLD)])
def test_the_app_action_says_which_it_did_and_both_builds(store, monkeypatch, latest, running, action, build):
    restarts = []
    monkeypatch.setattr(actions, "_spawn_gateway_restart", lambda *_a, **kw: restarts.append(kw) or (None, False))
    store["running"] = running
    answer = asyncio.run(actions.restart_fork_runtime(actions.BackendRestartRequest(latest=latest)))
    assert (answer["ok"], answer["action"], answer["before"], answer["build"]) == (True, action, running, build)
    assert len(restarts) == (action == "restart")


def test_a_plain_restart_names_its_builds_and_the_staged_one(store, monkeypatch, capsys):
    pids = iter([10, 11])
    monkeypatch.setattr("gateway.status.get_running_pid", lambda: next(pids))
    now.restart_command(SimpleNamespace(latest=False), lambda _args: None)
    said = capsys.readouterr().out
    assert f"Build before: {OLD[:12]}. Build now: {OLD[:12]}." in said
    assert f"Build {NEW[:12]} is staged" in said and "--latest" in said


def test_the_command_reports_a_switch_that_was_rolled_back(store, tmp_path, monkeypatch, capsys):
    monkeypatch.setattr(now.time, "sleep", lambda _s: update._update_job(
        tmp_path, state="failed", error="NEW did not verify."))
    monkeypatch.setattr("hermes_cli.gateway_lifecycle_guards.refuse_while_sessions_live", lambda *_a: None)
    with pytest.raises(SystemExit) as stopped:
        now.restart_command(SimpleNamespace(latest=True), None)
    said = capsys.readouterr()
    assert stopped.value.code == 1
    assert f"NEW did not verify. Build before: {OLD[:12]}. Build now: {OLD[:12]}." in said.out + said.err
