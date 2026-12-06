import json
import shlex
from unittest.mock import patch

import pytest

from hermes_cli import fork_runtime_release as release
from hermes_cli import fork_runtime_services as services
from hermes_cli._launchers import runtime_command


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
    candidate = release.Release.parse("20261206.1200-aaaaaaaaaaaa", "a" * 40)
    directory = tmp_path / candidate.build
    monkeypatch.setattr(release, "_git", lambda: ["git"])

    def run(argv, cwd, env, *, read=False):
        assert cwd == directory / "source"
        assert env["HERMES_RUNTIME_DIR"] == str(directory / "tools")
        assert env["HOME"] != str(tmp_path)
        if argv[1:2] == ["rev-parse"]:
            return candidate.commit + "\n"
        if argv[1:3] == ["-m", "pm.build_env"]:
            assert "--exact-lock" not in argv and "--resolve" not in argv
            executable = directory / "venv/bin/hermes"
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


@pytest.fixture
def fake_units(tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    monkeypatch.setattr(services, "_confirm", lambda *_: None)
    originals = {
        "hermes-gateway.service": ["/old/bin/hermes", "-p", "work", "gateway", "run", "--replace"],
        "hermes-dashboard.service": ["/elsewhere/bin/python", "-m", "hermes_cli.main", "--profile=work",
                                     "dashboard", "--host", "127.0.0.1", "--port", "9119", "--no-open"],
    }
    state = {"active": None, "mismatch": False}
    effective = originals.copy()

    def command(program, *args):
        if program == "busctl":
            kind = args[1]
            if kind == "call":
                return json.dumps({"data": [args[-1]]})
            argv = effective[args[3]]
            return json.dumps({"data": [[argv[0], argv, [], 0, 0, 0, 0, 0, 0, 0]]})
        if args[0] == "show":
            active = args[2] == state["active"]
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
    state["active"] = "hermes-dashboard.service"
    with pytest.raises(ValueError, match="hermes-dashboard.service is active"):
        services.services(tmp_path, "apply", build)
    assert effective == originals
    state.update(active=None, mismatch=True)
    with pytest.raises(ValueError, match="differ after systemd reload"):
        services.services(tmp_path, "apply", build)
    assert effective == originals
    services.services(tmp_path, "rollback")
    assert effective == originals
