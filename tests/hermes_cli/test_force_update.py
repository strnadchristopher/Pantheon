"""Force update: record, cut, switch, prove, continue, and never cut a release part-way.

The worker runs for real against a seeded ledger; only systemd, the service journal and the gateway's own
answers are stood in for. ``tests/gateway/test_journey_forced_update_resume.py`` covers the gateway's side.
"""
from __future__ import annotations

import json
import sqlite3
import time
from contextlib import contextmanager
from pathlib import Path

import pytest

from gateway import force_update
from hermes_cli import backend_update_status as status
from hermes_cli import force_update_record as record
from hermes_cli import fork_runtime_release as release
from hermes_cli import fork_runtime_services as services
from hermes_cli import fork_runtime_update as update

NEW, OLD = "b" * 40, "a" * 40


def _call(command, name="terminal"):
    key = "command" if name == "terminal" else "code"
    return [{"id": "c1", "function": {"name": name, "arguments": json.dumps({key: command})}}]


class Ledger:
    """The few tables the record reads, with the columns the gateway gives them."""

    def __init__(self, home: Path):
        self.home = home
        home.mkdir(parents=True, exist_ok=True)
        self._write("state.db", """
            CREATE TABLE session_admissions (seq INTEGER PRIMARY KEY, admission_id TEXT, request_id TEXT,
                principal_id TEXT, target_session_id TEXT, status TEXT, outcome TEXT);
            CREATE TABLE sessions (id TEXT, title TEXT, parent_session_id TEXT, end_reason TEXT, ended_at REAL,
                started_at REAL, last_activity_at REAL);
            CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, tool_call_id TEXT, tool_calls TEXT);
        """)
        self._write("projects.db", """
            CREATE TABLE projects (id TEXT, name TEXT);
            CREATE TABLE project_cards (project_id TEXT, session_id TEXT, title TEXT);
            CREATE TABLE thread_agents (session_id TEXT, name TEXT);
        """)

    def _write(self, name, script, *args):
        db = sqlite3.connect(self.home / name)
        with db:
            db.executescript(script) if not args else db.execute(script, args)
        db.close()

    def state(self, sql, *args):
        self._write("state.db", sql, *args)

    def thread(self, sid, command, *, agent, project="Pantheon"):
        self.state("INSERT INTO session_admissions VALUES (NULL, ?, ?, 'uid:1', ?, 'started', NULL)", "adm-" + sid, "req-" + sid, sid)
        self.state("INSERT INTO sessions (id, title, started_at) VALUES (?, ?, 1)", sid, "chat " + sid)
        self.state("INSERT INTO messages VALUES (NULL, ?, 'assistant', NULL, ?)", sid, json.dumps(_call(command)))
        self._write("projects.db", "INSERT INTO projects VALUES (?, ?)", project, project)
        self._write("projects.db", "INSERT INTO project_cards VALUES (?, ?, ?)", project, sid, "Card " + sid)
        self._write("projects.db", "INSERT INTO thread_agents VALUES (?, ?)", sid, agent)

    def answer(self, sid):
        self.state("INSERT INTO messages VALUES (NULL, ?, 'tool', 'c1', NULL)", sid)

    def cut_and_continue(self):
        """What the gateway does to every running turn across one forced restart."""
        db = sqlite3.connect(self.home / "state.db")
        with db:
            for admission, sid in db.execute(
                    "SELECT admission_id, target_session_id FROM session_admissions WHERE status = 'started'").fetchall():
                db.execute("UPDATE session_admissions SET status = 'terminal', outcome = 'interrupted' WHERE admission_id = ?", (admission,))
                db.execute("INSERT INTO session_admissions VALUES (NULL, ?, ?, 'uid:1', ?, 'started', NULL)",
                           (admission + "+", record.RESUME_PREFIX + admission, sid))
        db.close()


class Backend:
    """systemd, the service journal and the gateway's answers, in the order the worker used them."""

    def __init__(self, ledger, monkeypatch):
        self.ledger, self.calls, self.healthy, self.marks = ledger, [], {OLD, NEW}, []
        self.running = OLD

        @contextmanager
        def session(_root, *, interactive=True):
            yield self.change

        monkeypatch.setattr(services, "service_session", session)
        monkeypatch.setattr(services, "preflight_apply", lambda _root: None)
        monkeypatch.setattr(update, "_systemctl", self.systemctl)
        monkeypatch.setattr(update, "_cut_threads", lambda _home: self.calls.append("cut"))
        monkeypatch.setattr(update, "_serves", lambda _home, commit=None: self.running in self.healthy)
        monkeypatch.setattr(update, "_active_work", lambda: [{"kind": "cron", "title": "Nightly digest"}, {"kind": "chat"}])
        monkeypatch.setattr("hermes_cli.web_routers.update_wait._candidate_gateway_homes", lambda: [ledger.home])
        monkeypatch.setattr("hermes_cli.version_info.get_code_identity", lambda: {"sha": OLD})

    def systemctl(self, verb, *_units):
        self.calls.append(verb)
        self.marks.append(force_update.running(home=self.ledger.home))
        if verb == "stop":
            self.ledger.cut_and_continue()

    def change(self, action, _build=None):
        self.calls.append(action)
        if action == "apply":
            self.running = NEW
        if action == "rollback":
            self.running = OLD
        return {"build": self.running, "services": {"gateway": {"verified": True}}}


@pytest.fixture
def root(tmp_path, monkeypatch):
    root = tmp_path / "runtime"
    (root / "job").mkdir(parents=True)
    (root / "releases").mkdir()
    (root / "selection.json").write_text(json.dumps({"current": NEW, "previous": OLD}))
    monkeypatch.setattr(release, "_selected_release", lambda _root: release.Release.parse(NEW, NEW))
    monkeypatch.setattr(release, "release_root", lambda: root)
    clock = iter(range(10**6))
    monkeypatch.setattr(update.time, "sleep", lambda _s: None)
    monkeypatch.setattr(update.time, "monotonic", lambda: next(clock))
    return root


@pytest.fixture
def ledger(tmp_path, monkeypatch):
    home = tmp_path / "home"
    monkeypatch.setenv("HERMES_HOME", str(home))
    ledger = Ledger(home)
    (home / "config.yaml").write_text("{}")
    return ledger


@pytest.fixture
def backend(ledger, monkeypatch):
    return Backend(ledger, monkeypatch)


def _run(root, run_id="1", force=True):
    release._atomic_json(root / update.JOB, {
        "action": "cutover", "channel": "beta", "build": NEW, "commit": NEW, "run_id": run_id, "run_lock": True,
        "state": "running", "pid": None, "started_at": time.time(), "error": None, **({"force": True} if force else {})})
    code = update.run_job(root, "cutover", "beta", NEW, run_id)
    return code, update.read_job(root), status.payload(root)


def test_running_threads_are_recorded_cut_and_continued_once(root, ledger, backend):
    ledger.thread("s1", "cargo test", agent="Erica")
    ledger.thread("s2", "sleep 100", agent="Paula", project="BloodVNC")
    code, job, public = _run(root)
    assert code == 0, job
    assert backend.calls[:4] == ["cut", "stop", "apply", "start"]
    assert backend.marks == ["1", "1"], "the mark must stand from the stop until the threads are accounted for"
    assert force_update.running(home=ledger.home) is None
    saved = json.loads((root / "force-updates/1.json").read_text())
    assert saved["previous"] == OLD and saved["target"] == NEW and saved["other_work"] == [{"kind": "cron", "title": "Nightly digest"}]
    assert [(t["project"], t["agent"], t["title"], t["state"], t["continuations"]) for t in saved["threads"]] == [
        ("Pantheon", "Erica", "Card s1", "continued", 1), ("BloodVNC", "Paula", "Card s2", "continued", 1)]
    assert "cargo test" in saved["threads"][0]["doing"]
    assert job["result"] == {"previous": OLD, "rolled_back": False, "continued": ["Erica: Card s1", "Paula: Card s2"],
                             "finished": [], "not_continued": [], "routines_stopped": ["Nightly digest"]}
    assert (public["state"], public["forced"], public["threads_stopped"], public["threads_continued"]) == ("succeeded", True, 2, 2)
    assert "Erica" not in json.dumps(public) and "Card" not in json.dumps(public)


def test_an_unhealthy_version_is_rolled_back_and_the_threads_continue_there(root, ledger, backend):
    ledger.thread("s1", "cargo test", agent="Erica")
    backend.healthy = {OLD}
    code, job, public = _run(root)
    assert code == 1 and backend.running == OLD
    assert backend.calls == ["cut", "stop", "apply", "start", "verify", "cut", "stop", "rollback", "start"]
    assert public["state"] == "failed" and public["error"]["code"] == "unhealthy"
    assert job["result"]["rolled_back"] is True and job["result"]["continued"] == ["Erica: Card s1"]
    # Cut twice, continued twice, one continuation for each cut.
    assert json.loads((root / "force-updates/1.json").read_text())["threads"][0]["continuations"] == 2


def test_a_rollback_that_does_not_answer_either_is_reported(root, ledger, backend):
    ledger.thread("s1", "cargo test", agent="Erica")
    backend.healthy = set()
    _, _, public = _run(root)
    assert public["error"]["code"] == "restore_failed"


def test_a_release_in_progress_is_not_cut(root, ledger, backend):
    ledger.thread("s1", "make && gh release create v1.2 dist/*", agent="Erica")
    code, job, public = _run(root)
    assert code == 1 and backend.calls == [], "something was stopped"
    assert job["error"].startswith("Erica: Card s1 is partway through a release (gh release create v1.2")
    assert public["error"]["code"] == "protected" and "Erica" not in json.dumps(public)
    assert not (ledger.home / force_update.FILE).exists()


def test_the_update_goes_ahead_when_the_release_finishes(root, ledger, backend, monkeypatch):
    ledger.thread("s1", "gh release create v1.2", agent="Erica")
    waits = []

    def wait(_seconds):
        if update.read_job(root).get("holding"):
            waits.append(update.read_job(root)["holding"])
            if len(waits) == 3:
                ledger.answer("s1")
    monkeypatch.setattr(update.time, "sleep", wait)
    code, job, _ = _run(root)
    assert code == 0 and len(waits) == 3 and "Erica" in waits[0][0]
    assert job["holding"] == [] and backend.calls[0] == "cut"


def test_a_second_press_joins_the_running_update_and_a_later_one_starts_clean(root, ledger, backend, monkeypatch):
    candidate = release.Release.parse(NEW, NEW)
    started = []
    monkeypatch.setattr(update, "_spawn", lambda *args: started.append(args))
    monkeypatch.setattr(release, "latest", lambda _name: candidate)
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    monkeypatch.setattr(update, "START_GRACE", 10**10)
    assert update.start_update("beta", NEW, True) == update.start_update("beta", NEW, True) == {"ok": True, "build": NEW}
    assert len(started) == 1

    ledger.thread("s1", "cargo test", agent="Erica")
    assert _run(root, "1")[0] == 0
    assert _run(root, "2")[0] == 0
    first, second = (json.loads((root / f"force-updates/{run}.json").read_text())["threads"] for run in "12")
    # The second run cut the first run's continuation: a new turn, continued once more, never a twin.
    assert [t["admission_id"] for t in first] == ["adm-s1"] and [t["admission_id"] for t in second] == ["adm-s1+"]
    assert second[0]["state"] == "continued" and second[0]["continuations"] == 1


def test_only_force_skips_the_wait_for_running_work(root, ledger, backend, monkeypatch):
    monkeypatch.setattr(update, "_spawn", lambda *_args: None)
    monkeypatch.setattr(release, "latest", lambda _name: release.Release.parse(NEW, NEW))
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    monkeypatch.setattr(update, "START_GRACE", 10**10)
    assert update.start_update("beta", NEW)["waiting"] is True
    assert update.read_job(root) is None
    assert update.start_update("beta", NEW, True)["ok"] is True
    assert update.read_job(root)["force"] is True


def test_an_update_pauses_chats_only_between_steps_and_only_ones_that_continue(ledger):
    ledger.thread("s1", "sleep 5", agent="Marsha")
    ledger.state("ALTER TABLE session_admissions ADD COLUMN payload_json TEXT")
    assert not record.between_steps([ledger.home])  # a command would be cut
    ledger.answer("s1")
    assert record.between_steps([ledger.home])
    # A cron run keeps its own recovery: nothing would continue it, so it is waited for.
    ledger.state("UPDATE session_admissions SET principal_id = 'automation:cron', payload_json = ?",
                 json.dumps({"text": "x", "cron": {}}))
    assert not record.between_steps([ledger.home])


def test_a_detached_job_outlives_a_forced_stop_and_only_that(ledger, monkeypatch):
    from agent.client_lifecycle import ClientLifecycleMixin
    from terminal_backends.process_registry import ProcessRegistry, ProcessSession

    registry, killed = ProcessRegistry(), []
    for name, unit in (("detached", "hermes-worker-1.scope"), ("child", "")):
        registry._running[name] = ProcessSession(id=name, command=name, owner_task_id="chat", systemd_unit=unit)
    monkeypatch.setattr(registry, "kill_process", lambda pid, **_k: killed.append(pid) or {"status": "killed"})
    monkeypatch.setattr("terminal_backends.process_registry.process_registry", registry)
    agent = ClientLifecycleMixin()
    agent._process_owner_task_ids = {"chat"}

    def stop():
        killed.clear()
        registry.kill_all(source="gateway_shutdown", exclude_ids=force_update.kept_processes(registry))
        swept = sorted(killed)
        killed.clear()
        agent._close_task_resources("chat")
        return swept, sorted(killed)

    assert stop() == (["child", "detached"], ["child", "detached"])
    force_update.begin("1", 60)
    assert stop() == (["child"], ["child"])


def test_a_persons_restart_leaves_a_mark_that_is_not_an_update(ledger):
    force_update.begin_restart()
    assert force_update.running().startswith(force_update.RESTART_PREFIX)
    assert force_update.update_running() is None
    force_update.begin("1", 60)
    force_update.begin_restart()
    assert force_update.running() == force_update.update_running() == "1", "a restart replaced the update's mark"


@pytest.mark.parametrize(("command", "kind"), [
    ("gh release create v1 a.zip", "release"),
    ("cd app && npm publish --access public", "release"),
    ("git push origin main --follow-tags", "release"),
    ("bash scripts/release.sh 1.2", "release"),
    ("hostsh archie 'cd ~/x && ./install-local-build.sh'", "install"),
    ("ssh archie sudo pacman -U pkg.tar.zst", "install"),
    ("sudo apt-get install -y ffmpeg", "install"),
    ("xcrun devicectl device install app --device X app.ipa", "install"),
    ("uv run alembic upgrade head", "migration"),
    ("python3 tools/migrate_db.py", "migration"),
    ("git push origin feature", None),
    ("grep -rn 'gh release create' docs", None),
    ("pnpm install && cargo build", None),
    ("cat scripts/release.sh", None),
    ("pytest tests/test_install.py", None),
    ("git log --grep 'npm publish'", None),
])
def test_what_counts_as_a_step_that_must_finish(command, kind):
    found = record.protected_step("terminal", json.dumps({"command": command}))
    assert (found and found[0]) == kind


def test_a_release_run_from_code_is_protected_too():
    code = "from hermes_tools import terminal\nprint(terminal('gh release upload v1 x.zip')['output'])"
    assert record.protected_step("mcp__hermes__execute_code", json.dumps({"code": code}))[0] == "release"
    assert record.protected_step("terminal", "not json") is None


@pytest.mark.parametrize("command", [
    "curl -X POST http://127.0.0.1:9120/api/hermes/fork-runtime/update -d '{\"channel\":\"beta\",\"force\":true}'",
    "python3 -c \"import httpx; httpx.post(u+'/api/hermes/fork-runtime/update', json={'build': b, 'force': True})\"",
    "python -m hermes_cli.fork_runtime_update /r cutover beta x 1",
    "python -c 'from hermes_cli.fork_runtime_update import start_update; start_update(\"beta\", b, force=True)'",
])
def test_an_agent_cannot_press_force_update(command):
    from cron.lifecycle_guard import contains_gateway_lifecycle_command

    assert contains_gateway_lifecycle_command(command)


def test_an_agent_can_still_read_the_update_status():
    from cron.lifecycle_guard import contains_gateway_lifecycle_command

    assert not contains_gateway_lifecycle_command("curl http://127.0.0.1:9120/api/hermes/fork-runtime/check?channel=beta")
    assert not contains_gateway_lifecycle_command("git grep -n fork-runtime/update")
