"""Explicit fork agent-runtime updates. The release store is independent of user data."""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import time
import tomllib
from contextlib import contextmanager
from dataclasses import asdict, dataclass
from datetime import datetime
from pathlib import Path
from threading import Lock

import httpx

from hermes_platform.resolver import locate_command

FORK = "https://github.com/strnadchristopher/Pantheon"
# One feed per release channel. Stable is cut from `main` once its tests pass; beta is every
# build of the `beta` branch, named by a rolling release (scripts/desktop-fork/publish-release).
FEEDS = {
    "stable": FORK + "/releases/latest/download/latest.json",
    "beta": FORK + "/releases/download/channel-beta/latest.json",
}
FEED = FEEDS["stable"]
BUILD = re.compile(r"(\d{8}\.\d{4})-([0-9a-f]{12})")
SHA = re.compile(r"[0-9a-f]{40}")
_FEED_LOCK = Lock()
_FEED_TTL = 900
_feed_cache: tuple[float, str, Release | None] | None = None


@dataclass(frozen=True)
class Release:
    build: str
    commit: str

    @classmethod
    def parse(cls, build, commit):
        match = BUILD.fullmatch(build) if isinstance(build, str) else None
        if not match or not isinstance(commit, str) or not SHA.fullmatch(commit) or not commit.startswith(match[2]):
            raise ValueError("Invalid fork release identity")
        datetime.strptime(match[1], "%Y%m%d.%H%M")
        return cls(build, commit)


def channel() -> str:
    """The release channel this backend follows: ``stable`` unless beta was chosen.

    ``HERMES_FORK_CHANNEL`` wins (the CLI's ``--channel`` sets it). Otherwise it is the choice
    made in Pantheon's Settings, which the desktop saves as ``backendUpdateChannel`` in the
    profile's ``desktop/ui-settings.json``.
    """
    chosen = os.environ.get("HERMES_FORK_CHANNEL")
    if not chosen:
        try:
            from hermes_constants import get_hermes_home

            saved = json.loads((get_hermes_home() / "desktop" / "ui-settings.json").read_text(encoding="utf-8-sig"))
            chosen = saved["settings"].get("backendUpdateChannel")
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            chosen = None
    return chosen if chosen in FEEDS else "stable"


def latest(name: str | None = None) -> Release:
    with httpx.Client(follow_redirects=True, timeout=15) as client:
        result = client.get(FEEDS[name or channel()])
        result.raise_for_status()
        data = result.json()
    return Release.parse(data["buildId"], data["commit"])


def _advertised_release():
    global _feed_cache
    with _FEED_LOCK:
        now, name = time.monotonic(), channel()
        # A channel switch in Settings shows the other feed at once, not after the cache expires.
        if _feed_cache is None or _feed_cache[1] != name or now - _feed_cache[0] >= _FEED_TTL:
            try:
                result = latest(name)
            except (httpx.HTTPError, ValueError, KeyError, TypeError):
                result = None
            _feed_cache = (now, name, result)
        return _feed_cache[2]


def runtime_notice(identity, release, running_build=None):
    running = identity.get("sha")
    version = identity.get("version")
    available = (release is not None and running is not None and running != release.commit
                 and (running_build is None or release.build[:13] >= running_build[:13]))
    return {"enabled": True, "running_commit": running, "running_version": version,
            "available": release.build if available else None,
            "commit": release.commit if available else None}


def inference_status():
    from hermes_cli._startup_fast import project_root_str
    from hermes_cli.version_info import get_code_identity

    identity = get_code_identity()
    source = Path(project_root_str())
    match = BUILD.fullmatch(source.parent.name)
    sha = identity.get("sha")
    build = match[0] if match and sha and sha.startswith(match[2]) else None
    return runtime_notice(identity, _advertised_release(), build)


def release_root() -> Path:
    return Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "hermes-fork-runtime"


@contextmanager
def locked(root):
    import fcntl
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (root / "update.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def _read_selection(root):
    path = root / "selection.json"
    if not path.exists():
        return {"current": None, "previous": None}
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    for key in ("current", "previous"):
        if data[key] is not None and not BUILD.fullmatch(data[key]):
            raise ValueError("Invalid installed fork runtime selection")
    return data


def _atomic_json(path, data):
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as output:
        tmp = Path(output.name)
        json.dump(data, output)
        output.flush()
        os.fsync(output.fileno())
    try:
        tmp.replace(path)
    finally:
        tmp.unlink(missing_ok=True)


def _environment(scratch):
    env = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL", "SSL_CERT_FILE", "SSL_CERT_DIR")
           if key in os.environ}
    scratch.mkdir(parents=True, exist_ok=True)
    env.update(HOME=str(scratch), HERMES_HOME=str(scratch / "profile"),
               HERMES_RUNTIME_DIR=str(scratch / "tools"), HERMES_DISABLE_LAZY_INSTALLS="1",
               GIT_TERMINAL_PROMPT="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)
    return env


def _git():
    command = locate_command("git").command
    if not command:
        raise ValueError("Git is unavailable")
    return [*command, "-c", "credential.helper=", "-c", "core.hooksPath=/dev/null"]


def _run(argv, cwd, env, *, read=False):
    # Version and Git probes are quick. Staging can compile dependencies on a cold machine.
    return subprocess.run(argv, cwd=cwd, env=env, check=True, text=True, encoding="utf-8",
                          stdout=subprocess.PIPE if read else None, timeout=60 if read else 3600).stdout


def _version(directory, env):
    source = directory / "source"
    version = tomllib.loads((source / "pyproject.toml").read_text(encoding="utf-8-sig"))["project"]["version"]
    output = _run([str(directory / "venv/bin/python"), "-I", "-c",
                   "from importlib.metadata import version; from pathlib import Path; import run_agent, fastapi; "
                   "assert Path(run_agent.__file__).resolve().is_relative_to(Path.cwd()); print(version('hermes-agent'))"],
                  source, env, read=True)
    if version not in output.splitlines():
        raise ValueError("Installed runtime version does not match the release source")
    return version


def _verified(root, build):
    if not isinstance(build, str) or not BUILD.fullmatch(build):
        raise ValueError("Invalid fork build ID")
    directory = root / "releases" / build
    receipt = json.loads((directory / "verified.json").read_text(encoding="utf-8-sig"))
    release = Release.parse(receipt["build"], receipt["commit"])
    if (release.build != build or not (directory / "venv/bin/hermes").is_file()
            or not (directory / "source/hermes_cli/web_dist/index.html").is_file()):
        raise ValueError("Incomplete verified fork runtime")
    with tempfile.TemporaryDirectory() as scratch:
        env = _environment(Path(scratch))
        source = directory / "source"
        commit = _run([*_git(), "rev-parse", "HEAD"], source, env, read=True).strip()
        if (commit != release.commit or _run([*_git(), "status", "--porcelain", "--untracked-files=no"],
                                             source, env, read=True).strip()
                or _version(directory, env) != receipt["version"]):
            raise ValueError("Fork runtime verification failed")
    return directory, receipt


def stage(root, release):
    directory = root / "releases" / release.build
    with locked(root):
        if (directory / "verified.json").is_file():
            return _verified(root, release.build)[1]
        # The virtual environment's entry points use absolute paths. A staged release stays
        # at its permanent address and becomes usable only when its verified receipt exists.
        if directory.exists():
            abandoned = Path(tempfile.mkdtemp(prefix="interrupted-", dir=directory.parent))
            directory.rename(abandoned / directory.name)
        return _stage_candidate(directory, release)


def _stage_candidate(directory, release):
    directory.mkdir(parents=True, mode=0o700)
    with tempfile.TemporaryDirectory() as scratch:
        scratch = Path(scratch)
        env = _environment(scratch)
        # The venv links to PM's Python. Retain that release's toolchain along
        # with its dependencies so later releases cannot invalidate rollback.
        env["HERMES_RUNTIME_DIR"] = str(directory / "tools")
        source = directory / "source"
        source.mkdir()
        git = _git()
        _run([*git, "init", "--quiet"], source, env)
        _run([*git, "fetch", "--quiet", "--depth=1", FORK + ".git",
              f"refs/tags/fork-{release.build}"], source, env)
        commit = _run([*git, "rev-parse", "FETCH_HEAD^{commit}"], source, env, read=True).strip()
        if commit != release.commit:
            raise ValueError("Fork tag commit does not match the release manifest")
        _run([*git, "checkout", "--quiet", "--detach", commit], source, env)
        _run([sys.executable, "-m", "pm.build_env", "--source", str(source),
              "--out", str(directory / "venv"), "--extra", "web", "--cache", str(scratch / "cache")], source, env)
        _stage_plugin_dependencies(directory, source, env)
        _stage_dashboard(directory, source, env)
    with tempfile.TemporaryDirectory() as scratch:
        receipt = {**asdict(release), "version": _version(directory, _environment(Path(scratch)))}
    if not (directory / "venv/bin/hermes").is_file():
        raise ValueError("Fork runtime executable is missing")
    _atomic_json(directory / "verified.json", receipt)
    return receipt


def _stage_plugin_dependencies(directory, source, env):
    from hermes_constants import get_hermes_home
    from pm.plugin_declarations import read_python_declaration
    from pm.plugins_state import _enabled_from_config, _provider_from_config, read_home_selection
    from pm.workspace import selected_plugin_dir

    home = get_hermes_home()
    requirements = []
    config = read_home_selection(home) or {}
    selected = _enabled_from_config(config, home / "plugins")
    provider = _provider_from_config(home, config)
    if provider and provider not in {name for name, _tree in selected}:
        selected.append((provider, None))
    for name, tree in selected:
        tree = tree or selected_plugin_dir(home / "plugins", name)
        if tree is not None:
            requirements.extend(read_python_declaration(tree).install_requirements)
    if not requirements:
        return
    # Resolve tools in the release-owned store, with the same isolated build home.
    _run([str(directory / "venv/bin/python"), "-I", "-c",
          "import json, sys; from pathlib import Path; from pm.environment import managed_environment; "
          "environment = managed_environment(Path(sys.argv[1]), cache=Path(sys.argv[2]), explicit=True); "
          "environment.install_requirements(json.loads(sys.argv[3])); "
          "environment.check(Path(sys.argv[4]))",
          str(directory / "venv"), str(Path(env["HOME"]) / "cache"),
          json.dumps(list(dict.fromkeys(requirements))), str(source / "uv.lock")], source, env)


def _stage_dashboard(directory, source, env):
    _run([str(directory / "venv/bin/python"), "-I", "-c",
          "from pathlib import Path; from hermes_cli.source_build import source_build_env, "
          "prepare_source_dependencies, build_source_web; "
          "root = Path.cwd(); env = source_build_env(explicit=True); "
          "prepare_source_dependencies(root, ('ui-tui', 'web'), env=env, explicit=True); "
          "build_source_web(root, env=env)"], source, env)
    if not (source / "hermes_cli/web_dist/index.html").is_file():
        raise ValueError("Staged dashboard build is missing")


def activate(root, build=None):
    with locked(root):
        selection = _read_selection(root)
        target = build if build is not None else selection["previous"]
        _, receipt = _verified(root, target)
        if target != selection["current"]:
            _atomic_json(root / "selection.json", {"current": target, "previous": selection["current"]})
        return receipt


def check(root):
    from gateway.status import get_runtime_status_running_pid, read_runtime_status
    status = read_runtime_status() or {}
    running = get_runtime_status_running_pid(status)
    release = latest()
    current = _read_selection(root)["current"]
    available = current is None or (release.build != current and release.build[:13] >= current[:13])
    return {"current": current, "channel": channel(), "available": release.build if available else None,
            "commit": release.commit, "running_commit": status.get("code_sha") if running else None,
            "running_version": status.get("code_version") if running else None}


def command(args):
    root = Path(args.root).expanduser().resolve() if args.root else release_root().resolve()
    if getattr(args, "channel", None):
        os.environ["HERMES_FORK_CHANNEL"] = args.channel
    try:
        if args.action == "check":
            result = check(root)
        elif args.action == "stage":
            release = latest()
            if args.build != release.build:
                raise ValueError("The feed changed. Check the release and choose the advertised build.")
            result = stage(root, release)
        elif args.action in ("activate", "rollback"):
            result = activate(root, args.build if args.action == "activate" else None)
        elif args.action == "services":
            from hermes_cli.fork_runtime_services import services
            result = services(root, args.service_action, getattr(args, "build", None))
            if args.service_action == "verify" and not all(
                row["verified"] for row in result["services"].values()
            ):
                print(json.dumps(result))
                return 1
        else:
            build = _read_selection(root)["current"]
            if build is None:
                raise ValueError("No fork runtime has been activated")
            executable = root / "releases" / build / "venv/bin/hermes"
            if not (executable.parents[2] / "verified.json").is_file():
                raise ValueError("Incomplete verified fork runtime")
            args_for_runtime = args.hermes_args[1:] if args.hermes_args[:1] == ["--"] else args.hermes_args
            env = os.environ.copy()
            env.pop("VIRTUAL_ENV", None)
            env.pop("PYTHONHOME", None)
            env.pop("PYTHONPATH", None)
            env["HERMES_PYTHON"] = str(executable.with_name("python"))
            env["HERMES_INSTALL_STATE_DIR"] = str(executable.parents[2] / "install-state")
            env["PATH"] = os.pathsep.join((str(executable.parent), env.get("PATH", os.defpath)))
            os.execve(executable, [str(executable), *args_for_runtime], env)
        print(json.dumps(result))
        return 0
    except (OSError, ValueError, KeyError, EOFError, httpx.HTTPError, subprocess.SubprocessError) as exc:
        print(f"Fork runtime {args.action} failed: {exc}", file=sys.stderr)
        return 1


def build_parser(subparsers):
    import argparse
    parser = subparsers.add_parser("fork-runtime", help="Check and select a verified fork agent runtime on Linux")
    parser.add_argument("--root", help="Directory for isolated fork runtime releases")
    parser.add_argument("--channel", choices=sorted(FEEDS),
                        help="Release channel to read (default: the one chosen in Pantheon's Settings, else stable)")
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("check", help="Report the active and available fork release")
    commands.add_parser("stage", help="Build and verify the named release").add_argument("build")
    commands.add_parser("activate", help="Select the named release for future launches").add_argument("build")
    commands.add_parser("rollback", help="Select the previous verified release")
    service = commands.add_parser("services", help="Point the two stopped Linux user services at a verified release")
    service_actions = service.add_subparsers(dest="service_action", required=True)
    service_actions.add_parser("apply", help="Confirm and update both stopped service definitions").add_argument("build")
    service_actions.add_parser("rollback", help="Confirm and restore the previous stopped service definitions")
    service_actions.add_parser("verify", help="Show running build evidence for both services")
    commands.add_parser("run", help="Launch the selected fork runtime").add_argument("hermes_args", nargs=argparse.REMAINDER)
    parser.set_defaults(func=command)
