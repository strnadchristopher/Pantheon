import argparse
import hashlib
import io
import json
import shlex
import subprocess
from pathlib import Path
from unittest.mock import patch

import pytest

from hermes_cli import fork_runtime_release as release
from hermes_cli import fork_runtime_services as services
from hermes_cli._launchers import runtime_command


def test_beta_plugin_selection_covers_messaging_and_memory():
    import tomllib
    from pathlib import Path

    from packaging.requirements import Requirement

    root = Path(__file__).resolve().parents[2]
    project = tomllib.loads((root / "pyproject.toml").read_text(encoding="utf-8"))
    locked = tomllib.loads((root / "uv.lock").read_text(encoding="utf-8"))
    packages = {p["name"]: p["version"] for p in locked["package"]}
    selected = project["project"]["optional-dependencies"]["pantheon-plugins"]
    for spec in ("agentchatme>=1.0.3211,<2", "honcho-ai>=2.2.0,<3"):
        req = Requirement(spec)
        assert packages[req.name] in req.specifier
        assert f"{req.name}=={packages[req.name]}" in selected


def test_old_candidate_does_not_request_unknown_voice_extra(tmp_path):
    (tmp_path / "pyproject.toml").write_text("[project.optional-dependencies]\nweb=[]\n")
    assert release._optional_extras(tmp_path) == []


def test_native_voice_runtime_locks_webrtc_and_safe_audio_decoder():
    import tomllib
    from pathlib import Path

    from packaging.requirements import Requirement

    root = Path(__file__).resolve().parents[2]
    extras = tomllib.loads((root / "pyproject.toml").read_text())["project"]["optional-dependencies"]
    packages = tomllib.loads((root / "uv.lock").read_text())["package"]
    selected = {req.name: req for req in map(Requirement, extras["pantheon-rtc"])}
    assert {"aiortc", "av"} <= selected.keys()
    for name, requirement in selected.items():
        versions = {p["version"] for p in packages if p["name"] == name}
        assert versions and all(version in requirement.specifier for version in versions)
    assert "18.1.0" not in selected["av"].specifier  # yanked: custom-layout audio double free


def test_release_rejects_commit_mismatch():
    with pytest.raises(ValueError, match="identity"):
        release.Release.parse("20261206.1200-aaaaaaaaaaaa", "b" * 40)


def test_activation_and_rollback_keep_selection_on_failed_verification(tmp_path):
    first = "20261206.1200-aaaaaaaaaaaa"
    second = "20261206.1400-bbbbbbbbbbbb"
    config = tmp_path / "profile" / "config.yaml"
    config.parent.mkdir()
    config.write_text("model: existing\n", encoding="utf-8")

    def verified(root, build):
        if build not in (first, second):
            raise ValueError("Invalid release")
        return root / "releases" / build, {"build": build}

    with patch.object(release, "_verified", side_effect=verified):
        release.activate(tmp_path, first)
        with pytest.raises(ValueError):
            release.activate(tmp_path, "broken")
        assert json.loads((tmp_path / "selection.json").read_text())["current"] == first
        release.activate(tmp_path, second)
        assert release.activate(tmp_path)["build"] == first

    assert config.read_text(encoding="utf-8") == "model: existing\n"


def test_inference_notice_compares_the_running_backend_commit():
    candidate = release.Release.parse("20261206.1200-aaaaaaaaaaaa", "a" * 40)
    running = {"sha": "b" * 40, "version": "0.23.0"}
    status = release.runtime_notice(running, candidate)
    assert status["available"] == candidate.build
    assert status["running_commit"] == running["sha"]
    assert release.runtime_notice({"sha": candidate.commit}, candidate)["available"] is None
    assert release.runtime_notice({}, candidate)["available"] is None
    assert release.runtime_notice(running, None)["available"] is None
    assert release.runtime_notice(running, candidate, "20261206.1400-bbbbbbbbbbbb")["available"] is None


def test_stage_keeps_the_toolchain_and_only_publishes_after_dashboard_build(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "profile"))
    candidate = release.Release.parse("20261206.1200-aaaaaaaaaaaa", "a" * 40)
    directory = tmp_path / candidate.build
    monkeypatch.setattr(release, "_git", lambda: ["git"])

    def run(argv, cwd, env, *, read=False):
        assert cwd == directory / "source"
        assert env["HERMES_RUNTIME_DIR"] == str(directory / "tools")
        assert env["HOME"] != str(tmp_path)
        if argv[1] == "fetch":
            assert argv[-2:] == ["https://github.com/strnadchristopher/Pantheon.git",
                                 f"refs/tags/fork-{candidate.build}"]
        if argv[1:2] == ["checkout"]:
            (cwd / "pyproject.toml").write_text("[project.optional-dependencies]\nweb=[]\n")
        if argv[1:2] == ["rev-parse"]:
            return candidate.commit + "\n"
        if argv[1:3] == ["-m", "pm.build_env"]:
            assert "--exact-lock" not in argv and "--resolve" not in argv
            executable = release._entry(directory, "hermes")
            executable.parent.mkdir(parents=True)
            executable.touch()

    def dashboard(staged, source, env):
        assert staged == directory and source == directory / "source"
        assert not (directory / "verified.json").exists()
        assert env["HERMES_HOME"].startswith(env["HOME"])

    monkeypatch.setattr(release, "_run", run)
    monkeypatch.setattr(release, "_stage_dashboard", dashboard)
    monkeypatch.setattr(release, "_version", lambda staged, env: "0.23.0")
    assert release._stage_candidate(directory, candidate) == {
        "build": candidate.build, "commit": candidate.commit, "version": "0.23.0"}


def test_stage_resumes_stalled_toolchains_and_reuses_verified_bytes(tmp_path, monkeypatch, capsys, caplog):
    from pm import downloader, install
    from pm.lock import Facts, Lockfile
    from pm.package import Package
    from pm.store import Store, current_target

    payload = b"pinned toolchain"
    digest = hashlib.sha256(payload).hexdigest()
    target = current_target()
    lock = Lockfile(tmp_path / "pins.json")
    lock.set_pin("test-tool", "1", {target: {"url": "https://example.invalid/tool", "sha256": digest}})
    package = Package()
    package.name = "test-tool"
    probes = []
    requests = []
    waits = []

    class Response(io.BytesIO):
        status = 206

        def __init__(self, data, first, last, stall):
            super().__init__(data)
            self.stall = stall
            self.headers = {
                "Content-Range": f"bytes {first}-{last}/{len(payload)}",
                "Content-Length": str(last - first + 1),
            }

        def read1(self, size=-1, /):
            if self.stall and self.tell() == len(self.getvalue()):
                raise TimeoutError("simulated stalled stream")
            return super().read1(size)

    def open_request(request, *, timeout):
        first, last = map(int, request.get_header("Range").removeprefix("bytes=").split("-"))
        if last:
            requests.append((first, timeout))
        else:
            probes.append(timeout)
        # Only a bounded read times out in this simulation. Attempt one sends
        # a short prefix, then attempt two stalls before its first byte.
        stall = last != 0 and timeout <= 20 and len(requests) <= 2
        data = payload[first:last + 1] if not stall else payload[first:5]
        return Response(data, first, last, stall)

    def unpack(archive, staged, _target):
        staged.mkdir()
        (staged / "tool").write_bytes(archive.read_bytes())

    def run(argv, cwd, env, *, read=False):
        if argv[1:2] == ["rev-parse"]:
            return cwd.parent.name + "\n"
        if argv[1:2] == ["checkout"]:
            (cwd / "pyproject.toml").write_text("[project.optional-dependencies]\nweb=[]\n")
        if argv[1:3] == ["-m", "pm.build_env"]:
            with monkeypatch.context() as child:
                for key, value in env.items():
                    child.setenv(key, value)
                store = Store(Path(env["HERMES_RUNTIME_DIR"]))
                entry = install._install(package, lock, Facts(store.root / "facts.json"), store, target)
                assert (entry / "tool").read_bytes() == payload
            executable = release._entry(cwd.parent, "hermes")
            executable.parent.mkdir(parents=True)
            executable.touch()

    monkeypatch.setattr(downloader._OPENER, "open", open_request)
    monkeypatch.setattr(downloader.Download, "_wait_retry", lambda _, seconds: waits.append(seconds))
    monkeypatch.setattr(package, "unpack", unpack)
    monkeypatch.setattr(release, "_git", lambda: ["git"])
    monkeypatch.setattr(release, "_run", run)
    monkeypatch.setattr(release, "_stage_plugin_dependencies", lambda *args, **kwargs: None)
    monkeypatch.setattr(release, "_stage_dashboard", lambda *args: None)
    monkeypatch.setattr(release, "_version", lambda *args: "1")
    root = tmp_path / "runtime"

    release.stage(root, release.Release.beta("a" * 40))
    assert requests == [(0, 20), (5, 20), (5, 20)]
    assert waits == [1, 2]
    assert "5/16 bytes" in capsys.readouterr().err
    assert "no download bytes received for 20s" in caplog.text

    cold_probes = len(probes)
    release.stage(root, release.Release.beta("b" * 40))
    assert len(probes) == cold_probes and len(requests) == 3
    archive, = (root / "cache").rglob("tool")
    archive.write_bytes(b"corrupt")
    release.stage(root, release.Release.beta("c" * 40))
    assert requests[-1] == (0, 20) and len(requests) == 4
    assert archive.read_bytes() == payload

    archive.unlink()
    release._atomic_json(root / "selection.json", {"current": "c" * 40, "previous": None})
    repair_probes = len(probes)
    release.stage(root, release.Release.beta("d" * 40))
    assert len(probes) == repair_probes and len(requests) == 4

    seed = root / "releases" / ("c" * 40) / "tools" / package.store_entry("1", target) / "tool"
    seed.write_bytes(b"corrupt")
    release.stage(root, release.Release.beta("e" * 40))
    assert requests[-1] == (0, 20) and len(requests) == 5


@pytest.mark.parametrize("dependencies,fail", [(True, False), (True, True), (False, False)])
def test_stage_installs_enabled_plugin_dependencies_before_publication(tmp_path, monkeypatch, dependencies, fail):
    home = tmp_path / "profile"
    home.mkdir()
    monkeypatch.setenv("HERMES_HOME", str(home))
    (home / "config.yaml").write_text(
        "plugins:\n  enabled: [selected, denied]\n  disabled: [denied]\n", encoding="utf-8")
    for name in ("selected", "denied", "unselected"):
        tree = home / "plugins" / name
        tree.mkdir(parents=True)
        deps = ("pip_dependencies: ['httpx>=0.27; python_version >= \"3.11\"']\n"
                "python_dependencies: [packaging>=24]\n") if dependencies else ""
        if name != "selected":
            deps = f"pip_dependencies: [{name}-must-not-install==999]\n"
        (tree / "plugin.yml").write_text(f"name: {name}\n{deps}", encoding="utf-8")
    candidate = release.Release.parse("20261206.1200-aaaaaaaaaaaa", "a" * 40)
    root = tmp_path / "runtime"
    directory = root / "releases" / candidate.build
    events = []
    monkeypatch.setattr(release, "_git", lambda: ["git"])

    def run(argv, cwd, env, *, read=False):
        assert cwd == directory / "source"
        assert env["HERMES_HOME"] != str(home)
        assert env["HERMES_RUNTIME_DIR"] == str(directory / "tools")
        assert not (directory / "verified.json").exists()
        if argv[1:2] == ["checkout"]:
            (cwd / "pyproject.toml").write_text("[project.optional-dependencies]\nweb=[]\n")
        if argv[1:2] == ["rev-parse"]:
            return candidate.commit + "\n"
        if argv[1:3] == ["-m", "pm.build_env"]:
            events.append("build")
            executable = release._entry(directory, "hermes")
            executable.parent.mkdir(parents=True)
            executable.touch()
        elif argv[0] == str(release._entry(directory, "python")):
            assert events == ["build"]
            assert argv[-4] == str(directory / "venv")
            assert json.loads(argv[-2]) == [
                'httpx>=0.27; python_version >= "3.11"', 'packaging>=24']
            events.append("install")
            if fail:
                raise subprocess.CalledProcessError(1, argv)

    def dashboard(*args):
        events.append("dashboard")

    def version(*args):
        events.append("verify")
        return "0.23.0"

    monkeypatch.setattr(release, "_run", run)
    monkeypatch.setattr(release, "_stage_dashboard", dashboard)
    monkeypatch.setattr(release, "_version", version)
    if fail:
        with pytest.raises(subprocess.CalledProcessError):
            release.stage(root, candidate)
        assert events == ["build", "install"]
        assert not (directory / "verified.json").exists()
        with pytest.raises(FileNotFoundError):
            release._verified(root, candidate.build)
    else:
        release.stage(root, candidate)
        assert events == ["build", *(["install"] if dependencies else []), "dashboard", "verify"]
        assert (directory / "verified.json").is_file()
    assert not (root / "selection.json").exists()


@pytest.mark.parametrize("disabled", [False, True])
def test_stage_memory_provider_uses_pyproject_pin_only_in_active_home(tmp_path, monkeypatch, disabled):
    home = tmp_path / "profile"
    tree = home / "plugins" / "honcho"
    tree.mkdir(parents=True)
    monkeypatch.setenv("HERMES_HOME", str(home))
    (home / "config.yaml").write_text(
        "memory:\n  provider: honcho\nplugins:\n  disabled: "
        + ("[honcho]" if disabled else "[]") + "\n", encoding="utf-8")
    (tree / "plugin.yml").write_text(
        "name: honcho\npip_dependencies: [honcho-ai>=1.0]\n", encoding="utf-8")
    (tree / "pyproject.toml").write_text(
        '[project]\nname = "honcho-plugin"\nversion = "0.1.0"\n'
        'dependencies = ["honcho-ai>=2.2.0,<3"]\n', encoding="utf-8")
    # A sibling profile must never contribute dependencies to this release.
    other = home / "profiles" / "other"
    (other / "plugins" / "unrelated").mkdir(parents=True)
    (other / "config.yaml").write_text("plugins:\n  enabled: [unrelated]\n", encoding="utf-8")
    (other / "plugins" / "unrelated" / "plugin.yml").write_text(
        "name: unrelated\npip_dependencies: [unrelated==999]\n", encoding="utf-8")
    def reject_profile_scan():
        pytest.fail("release staging must only read the active home")

    monkeypatch.setattr("pm.plugins_state.dependency_homes", reject_profile_scan)
    calls = []
    monkeypatch.setattr(release, "_run", lambda *args: calls.append(args))
    release._stage_plugin_dependencies(tmp_path / "release", tmp_path / "source", {"HOME": str(tmp_path)})
    assert len(calls) == (0 if disabled else 1)
    if calls:
        assert json.loads(calls[0][0][-2]) == ["honcho-ai>=2.2.0,<3"]


@pytest.mark.parametrize("fail_check", [False, True])
def test_stage_plugin_script_installs_then_checks_and_propagates_failure(tmp_path, monkeypatch, fail_check):
    import sys
    from pm import environment  # noqa: TID251 — replace the child script's PM boundary

    home = tmp_path / "profile"
    tree = home / "plugins" / "selected"
    tree.mkdir(parents=True)
    monkeypatch.setenv("HERMES_HOME", str(home))
    (home / "config.yaml").write_text("plugins:\n  enabled: [selected]\n", encoding="utf-8")
    (tree / "plugin.yml").write_text(
        "name: selected\npip_dependencies: [packaging>=24]\n", encoding="utf-8")
    directory, source = tmp_path / "release", tmp_path / "source"
    events = []

    class FakeEnvironment:
        def install_requirements(self, requirements):
            assert requirements == ["packaging>=24"]
            events.append("install")

        def check(self, lock):
            assert lock == source / "uv.lock"
            events.append("check")
            if fail_check:
                raise RuntimeError("inconsistent environment")

    def managed(destination, *, cache, explicit):
        assert destination == directory / "venv"
        assert cache == tmp_path / "cache"
        assert explicit is True
        return FakeEnvironment()

    def run(argv, cwd, env):
        # Execute the exact child program with its real argv and a fake PM boundary.
        with monkeypatch.context() as child:
            child.setattr(sys, "argv", ["-c", *argv[4:]])
            child.setattr(environment, "managed_environment", managed)
            exec(compile(argv[3], "<plugin-dependency-child>", "exec"), {})

    monkeypatch.setattr(release, "_run", run)
    if fail_check:
        with pytest.raises(RuntimeError, match="inconsistent environment"):
            release._stage_plugin_dependencies(directory, source, {"HOME": str(tmp_path)})
    else:
        release._stage_plugin_dependencies(directory, source, {"HOME": str(tmp_path)})
    assert events == ["install", "check"]


@pytest.fixture
def fake_units(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    monkeypatch.setattr(services, "_confirm", lambda *_: None)
    originals = {
        "hermes-gateway.service": ["/old/bin/hermes", "-p", "work", "gateway", "run", "--replace"],
        "hermes-dashboard.service": ["/elsewhere/bin/python", "-m", "hermes_cli.main", "--profile=work",
                                     "dashboard", "--host", "127.0.0.1", "--port", "9119", "--no-open"],
    }
    state = {"active": set(), "mismatch": False}
    effective = originals.copy()

    def command(program, *args):
        if program == "busctl":
            kind = args[1]
            if kind == "call":
                return json.dumps({"data": [args[-1]]})
            argv = effective[args[3]]
            return json.dumps({"data": [[argv[0], argv, [], 0, 0, 0, 0, 0, 0, 0]]})
        if args[0] == "show":
            active = args[2] in state["active"]
            return ("LoadState=loaded\nNeedDaemonReload=no\nJob=0\nControlPID=0\n" +
                    ("ActiveState=active\nMainPID=42\n" if active else "ActiveState=inactive\nMainPID=0\n"))
        assert args == ("daemon-reload",)
        for name, argv in originals.items():
            path = services._systemd_dir() / f"{name}.d" / services.DROPIN
            if path.exists():
                effective[name] = shlex.split(next(
                    line.removeprefix("ExecStart=") for line in path.read_text().splitlines()
                    if line.startswith("ExecStart=") and line != "ExecStart="))
            else:
                effective[name] = argv
        if state["mismatch"]:
            name = "hermes-dashboard.service"
            effective[name] = [*effective[name], "--wrong"]
            state["mismatch"] = False
        return ""

    def verified(root, build):
        return root / "releases" / build, {"build": build, "commit": "a" * 40, "version": "0.23.0"}

    monkeypatch.setattr(services, "_user_command", command)
    monkeypatch.setattr(services, "_verified", verified)
    return originals, effective, state


@pytest.mark.platforms("linux")
def test_services_preserve_each_cli_and_restore_both(tmp_path, fake_units):
    originals, effective, _ = fake_units
    build = "20261206.1200-aaaaaaaaaaaa"
    result = services.services(tmp_path, "apply", build)
    python = str(tmp_path / "releases" / build / "venv/bin/python")
    gateway, dashboard = effective.values()
    assert gateway == [python, "-I", "-m", "hermes_cli.main", *originals["hermes-gateway.service"][1:]]
    assert dashboard[:3] == [python, "-I", "-c"]
    assert dashboard[4:] == originals["hermes-dashboard.service"][3:]
    assert "os.environ.setdefault('HERMES_WEB_DIST'" in dashboard[3]
    assert result["release"]["commit"] == "a" * 40
    assert services.services(tmp_path, "verify")["services"]["hermes-dashboard.service"]["verified"] is False
    services.services(tmp_path, "rollback")
    assert effective == originals


@pytest.mark.platforms("linux")
def test_gateway_stop_hooks_follow_the_selected_release(tmp_path, fake_units):
    build = "20261206.1200-aaaaaaaaaaaa"
    services.services(tmp_path, "apply", build)
    python = str(tmp_path / "releases" / build / "venv/bin/python")
    texts = {name: (services._systemd_dir() / f"{name}.d" / services.DROPIN).read_text() for name in services.UNITS}
    lines = texts["hermes-gateway.service"].splitlines()
    for key, module in (("ExecStop", "gateway.systemd_stop_mark"), ("ExecStopPost", "gateway.cgroup_cleanup")):
        reset, command = [line.removeprefix(key + "=") for line in lines if line.startswith(key + "=")]
        assert reset == "" and command.startswith("-")
        assert shlex.split(command[1:]) == [python, "-I", "-m", module]
    assert "ExecStop" not in texts["hermes-dashboard.service"]


def test_only_the_pinned_release_may_rewrite_the_unit(tmp_path):
    unit = tmp_path / "hermes-gateway.service"
    assert services.other_release_pinned(unit, tmp_path / "checkout") is False
    dropin = tmp_path / f"{unit.name}.d" / services.DROPIN
    dropin.parent.mkdir()
    dropin.write_text(f"[Service]\nExecStart={tmp_path}/releases/A/venv/bin/python -m hermes_cli.main\n")
    assert services.other_release_pinned(unit, tmp_path / "checkout") is True
    assert services.other_release_pinned(unit, tmp_path / "releases/B/source") is True
    assert services.other_release_pinned(unit, tmp_path / "releases/A/source") is False


@pytest.mark.platforms("linux")
def test_services_keep_generated_gateway_home_across_releases(tmp_path, fake_units):
    originals, effective, _ = fake_units
    gateway = "hermes-gateway.service"
    owning_home = tmp_path / "owning profile"
    originals[gateway] = effective[gateway] = runtime_command(
        tmp_path, ["gateway", "run", "--replace"], python="/old/bin/python3", home=owning_home)
    first, second = "20261206.1200-aaaaaaaaaaaa", "20261206.1400-bbbbbbbbbbbb"
    services.services(tmp_path, "apply", first)
    first_argv = effective[gateway]
    assert first_argv[1:3] == ["-I", "-c"]
    assert f"os.environ.get('HERMES_HOME') or {str(owning_home)!r};" in first_argv[3]
    assert first_argv[4:] == ["gateway", "run", "--replace"]
    services.services(tmp_path, "apply", second)
    assert effective[gateway][1:] == first_argv[1:]
    services.services(tmp_path, "rollback")
    assert effective[gateway] == first_argv


@pytest.mark.platforms("linux")
def test_services_refuse_active_dashboard_and_restore_on_reload_mismatch(tmp_path, fake_units):
    originals, effective, state = fake_units
    build = "20261206.1200-aaaaaaaaaaaa"
    state["active"] = {"hermes-dashboard.service"}
    with pytest.raises(ValueError, match="hermes-dashboard.service is active"):
        services.services(tmp_path, "apply", build)
    assert effective == originals
    state.update(active=set(), mismatch=True)
    with pytest.raises(ValueError, match="differ after systemd reload"):
        services.services(tmp_path, "apply", build)
    assert effective == originals
    services.services(tmp_path, "rollback")
    assert effective == originals


@pytest.mark.platforms("linux")
@pytest.mark.parametrize("outcome", [
    "verified", "verify-failed", "start-failed", "reload-failed", "stop-failed", "stop-timeout",
])
def test_detached_cutover_preserves_service_launchers_on_failure(tmp_path, fake_units, monkeypatch, outcome):
    from hermes_cli import fork_runtime_update as update

    originals, effective, state = fake_units
    root = tmp_path / "runtime"
    root.mkdir()
    build = "20261206.1200-aaaaaaaaaaaa"
    release._atomic_json(root / "selection.json", {"current": build, "previous": None})
    state["active"] = set(services.UNITS)
    events = []

    def systemctl(action, *units):
        assert units == tuple(services.UNITS)
        events.append(action)
        if action == "start":
            if outcome == "start-failed" and events == ["stop", "start"]:
                raise subprocess.CalledProcessError(1, ["systemctl", "start"])
            state["active"] = set(units)
        elif outcome in ("stop-failed", "stop-timeout"):
            state["active"].remove(units[0])
            if outcome == "stop-timeout":
                raise subprocess.TimeoutExpired(["systemctl", "stop"], 180)
            raise subprocess.CalledProcessError(1, ["systemctl", "stop"])
        else:
            state["active"].clear()

    def verify(change, target):
        rows = change("verify")
        return rows["build"] == target and all(row["verified"] for row in rows["services"].values())

    monkeypatch.setattr(update, "_systemctl", systemctl)
    monkeypatch.setattr(update, "_verifies", verify)
    monkeypatch.setattr(update.time, "sleep", lambda _: None)
    monkeypatch.setattr(update, "_active_work", list)
    monkeypatch.setattr(services, "_confirm", lambda *_: pytest.fail("cutover prompted for confirmation"))
    state["mismatch"] = outcome == "reload-failed"
    if outcome == "verified":
        next_unit = iter(services.UNITS)
        monkeypatch.setattr(services, "_running_argv", lambda _: effective[next(next_unit)])
        update._cutover(root, build)
        assert events == ["stop", "start"]
        assert effective != originals
    else:
        with pytest.raises((ValueError, subprocess.SubprocessError)):
            update._cutover(root, build)
        assert events == (["stop", "start"] if outcome in ("reload-failed", "stop-failed", "stop-timeout")
                          else ["stop", "start"] * 2)
        assert effective == originals
        assert not (services._systemd_dir() / ".hermes-fork-runtime/services.json").exists()
    assert state["active"] == set(services.UNITS)
    assert release._read_selection(root)["current"] == build


@pytest.mark.platforms("linux")
@pytest.mark.parametrize("contents", ["null", "[]"])
def test_automatic_apply_rejects_non_object_service_journal(tmp_path, monkeypatch, contents):
    from hermes_cli import fork_runtime_services as services

    journal = tmp_path / "recovery.json"
    journal.write_text(contents)
    monkeypatch.setattr(services, "UNITS", ())
    with pytest.raises(services.ServiceRestoreError, match="interrupted service change"):
        services._read_service_state("apply", journal, [], False)
    assert journal.read_text() == contents


@pytest.mark.platforms("linux")
def test_cutover_leaves_units_stopped_until_interrupted_restore_is_recovered(tmp_path, fake_units, monkeypatch):
    from hermes_cli import fork_runtime_update as update

    _, effective, state = fake_units
    previous = "20261207.0131-aaaaaaaaaaaa"
    build = "b" * 40
    services.services(tmp_path, "apply", previous)
    previous_argv = effective.copy()
    release._atomic_json(tmp_path / "selection.json", {"current": build, "previous": previous})
    state["active"] = set(services.UNITS)
    events = []

    def systemctl(action, *units):
        assert units == tuple(services.UNITS)
        events.append(action)
        state["active"] = set(units) if action == "start" else set()

    command, write = services._user_command, services._write_dropin
    dashboard = services._systemd_dir() / "hermes-dashboard.service.d" / services.DROPIN
    original_dashboard = dashboard.read_text()
    lose_reload_reply = fail_restore_write = True

    def user_command(program, *args):
        nonlocal lose_reload_reply
        result = command(program, *args)
        if args == ("daemon-reload",) and lose_reload_reply:
            lose_reload_reply = False
            raise subprocess.TimeoutExpired(["systemctl", "daemon-reload"], 15)
        return result

    def write_dropin(path, contents):
        nonlocal fail_restore_write
        if path == dashboard and contents == original_dashboard and fail_restore_write:
            fail_restore_write = False
            raise OSError("injected interrupted restore")
        write(path, contents)

    monkeypatch.setattr(services, "_user_command", user_command)
    monkeypatch.setattr(services, "_write_dropin", write_dropin)
    monkeypatch.setattr(update, "_systemctl", systemctl)
    monkeypatch.setattr(update.time, "sleep", lambda _: None)
    monkeypatch.setattr(update, "_active_work", list)

    with pytest.raises((ValueError, OSError)) as failure:
        update._cutover(tmp_path, build)
    assert events == ["stop"] and not state["active"]
    assert "rollback" in str(failure.value)
    assert dashboard.read_text() != original_dashboard
    with pytest.raises(ValueError, match="interrupted service change"):
        update._cutover(tmp_path, build)
    # Refused by the pre-stop check: a cutover that is going to refuse must not stop the services.
    assert events == ["stop"] and not state["active"]

    services.services(tmp_path, "rollback")
    assert effective == previous_argv
    assert dashboard.read_text() == original_dashboard
    assert release._read_selection(tmp_path)["current"] == build


@pytest.mark.platforms("linux")
def test_cutover_worker_uses_an_independent_systemd_user_unit(tmp_path, monkeypatch):
    from types import SimpleNamespace
    from hermes_cli import fork_runtime_update as update

    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "profile"))
    monkeypatch.setattr(update, "locate_command", lambda name: SimpleNamespace(command=[name]))
    started = []
    monkeypatch.setattr(update.subprocess, "run", lambda argv, **kwargs: started.append(argv))
    build = "a" * 40
    update._spawn(tmp_path, "cutover", "beta", build, "1234")
    command, = started
    assert command[:4] == ["systemd-run", "--user", "--collect", "--quiet"]
    assert "--unit=hermes-fork-cutover-1234" in command
    assert f"--setenv=HERMES_HOME={tmp_path / 'profile'}" in command
    assert command[command.index("--") + 2:] == [
        "-m", "hermes_cli.fork_runtime_update", str(tmp_path), "cutover", "beta", build, "1234",
    ]


@pytest.mark.parametrize("outcome", ["success", "moved", "compiler-failed", "stale-check"])
def test_beta_cli_applies_only_the_checked_branch_and_preserves_rollback(tmp_path, monkeypatch, capsys, outcome):
    root = tmp_path / "runtime"
    old = release.Release.parse("20261206.1200-aaaaaaaaaaaa", "a" * 40)
    new = release.Release.beta("a" * 12 + "b" * 28)
    old_dir = root / "releases" / old.build
    old_dir.mkdir(parents=True)
    release._atomic_json(old_dir / "verified.json",
                         {"build": old.build, "commit": old.commit, "version": "0.23.0"})
    release._atomic_json(root / "selection.json", {"current": old.build, "previous": None})
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "profile"))
    monkeypatch.setattr(release, "latest", lambda name=None: new)
    monkeypatch.setattr(release, "_git", lambda: ["git"])
    from gateway import status

    monkeypatch.setattr(status, "read_runtime_status", lambda: {"code_sha": old.commit, "code_version": "0.22.0"})
    monkeypatch.setattr(status, "get_runtime_status_running_pid", lambda _: 42)
    fetched = []

    def run(argv, cwd, env, *, read=False):
        assert cwd.is_relative_to(root)
        assert env["HOME"] != str(tmp_path / "profile")
        if argv[:2] == ["git", "fetch"]:
            assert argv[-2:] == [release.FORK + ".git", "refs/heads/beta"]
            fetched.append(cwd)
        if argv[:2] == ["git", "checkout"]:
            (cwd / "pyproject.toml").write_text("[project.optional-dependencies]\nmcp=[]\npantheon-rtc=[]\n")
        if argv[:2] == ["git", "rev-parse"]:
            if cwd.parent == old_dir:
                return old.commit
            return old.commit if outcome == "moved" else new.commit
        if argv[:2] == ["git", "status"]:
            return ""
        if argv[1:3] == ["-m", "pm.build_env"]:
            if outcome == "compiler-failed":
                raise subprocess.CalledProcessError(1, argv)
            assert "--resolve" not in argv
            assert [argv[i + 1] for i, arg in enumerate(argv) if arg == "--extra"] == [
                "web", "mcp", "pantheon-rtc", "pantheon-plugins"]
            executable = release._entry(cwd.parent, "hermes")
            executable.parent.mkdir(parents=True)
            executable.touch()

    def dashboard(directory, source, env):
        path = source / "hermes_cli" / "web_dist" / "index.html"
        path.parent.mkdir(parents=True)
        path.touch()

    path = old_dir / "source/hermes_cli/web_dist/index.html"
    path.parent.mkdir(parents=True)
    path.touch()
    old_executable = release._entry(old_dir, "hermes")
    old_executable.parent.mkdir(parents=True)
    old_executable.touch()
    monkeypatch.setattr(release, "_run", run)
    monkeypatch.setattr(release, "_version", lambda *_: "0.23.0")
    monkeypatch.setattr(release, "_stage_dashboard", dashboard)
    monkeypatch.setattr(release, "_stage_plugin_dependencies", lambda *_, locked_only: locked_only)
    parser = argparse.ArgumentParser()
    release.build_parser(parser.add_subparsers(required=True))
    prefix = ["fork-runtime", "--root", str(root), "--channel", "beta"]

    def cli(*argv):
        return release.command(parser.parse_args([*prefix, *argv]))

    assert cli("check") == 0
    assert json.loads(capsys.readouterr().out)["available"] == new.commit
    assert not fetched
    assert release._read_selection(root)["current"] == old.build
    assert cli("apply", "c" * 40 if outcome == "stale-check" else new.commit) == (0 if outcome == "success" else 1)
    assert len(fetched) == (outcome != "stale-check")
    if outcome == "success":
        assert release._read_selection(root) == {"current": new.build, "previous": old.build}
        applied = json.loads(capsys.readouterr().out)
        assert applied["selection_only"] is True
        assert any("fork-runtime run -- gateway run" in step for step in applied["handoff"])
        assert cli("check") == 0
        checked = json.loads(capsys.readouterr().out)
        assert checked["available"] is None
        assert checked["selected_commit"] == new.commit
        assert checked["running_commit"] == old.commit
        assert checked["running_version"] == "0.22.0"
        assert checked["handoff_required"] is True
        assert cli("rollback") == 0
    else:
        assert not (root / "releases" / new.build / "verified.json").exists()
    assert release._read_selection(root)["current"] == old.build


@pytest.mark.parametrize("changed", ["selection", "feed"])
def test_beta_apply_refuses_a_stale_activation(tmp_path, monkeypatch, capsys, changed):
    older = release.Release.beta("a" * 40)
    requested = release.Release.beta("b" * 40)
    newer = release.Release.beta("c" * 40)
    tip = requested
    monkeypatch.setattr(release, "latest", lambda _: tip)
    monkeypatch.setattr(release, "_verified", lambda root, build: (root, {"build": build}))
    release.activate(tmp_path, older.build)

    def stage(root, candidate):
        nonlocal tip
        assert candidate == requested
        if changed == "selection":
            release.activate(root, newer.build)
        else:
            tip = newer
        return {"build": candidate.build}

    monkeypatch.setattr(release, "stage", stage)
    parser = argparse.ArgumentParser()
    release.build_parser(parser.add_subparsers(required=True))
    args = parser.parse_args([
        "fork-runtime", "--root", str(tmp_path), "--channel", "beta", "apply", requested.build,
    ])
    assert release.command(args) == 1
    assert f"{changed} changed while staging" in capsys.readouterr().err
    assert release._read_selection(tmp_path) == (
        {"current": newer.build, "previous": older.build} if changed == "selection"
        else {"current": older.build, "previous": None}
    )
