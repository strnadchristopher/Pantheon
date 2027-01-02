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
BETA_REF = "refs/heads/beta"
FEEDS = {
    "stable": FORK + "/releases/latest/download/latest.json",
    "beta": FORK + ".git",
}
BUILD = re.compile(r"(\d{8}\.\d{4})-([0-9a-f]{12})")
SHA = re.compile(r"[0-9a-f]{40}")
_FEED_LOCK = Lock()
_FEED_TTL = 900
_feed_cache: tuple[float, str, Release | None] | None = None


@dataclass(frozen=True)
class Release:
    build: str
    commit: str

    @property
    def is_beta(self):
        return self.build == self.commit

    @classmethod
    def beta(cls, commit):
        if not isinstance(commit, str) or not SHA.fullmatch(commit):
            raise ValueError("Invalid Pantheon beta branch commit")
        return cls(commit, commit)

    @classmethod
    def parse(cls, build, commit):
        if build == commit:
            return cls.beta(commit)
        match = BUILD.fullmatch(build) if isinstance(build, str) else None
        if not match or not isinstance(commit, str) or not SHA.fullmatch(commit) or not commit.startswith(match[2]):
            raise ValueError("Invalid fork release identity")
        datetime.strptime(match[1], "%Y%m%d.%H%M")
        return cls(build, commit)


def channel() -> str:
    """The release channel this backend follows: ``stable`` unless beta was chosen.

    ``HERMES_FORK_CHANNEL`` takes precedence. Otherwise it is the choice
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


def _beta_commit() -> str:
    """The beta branch's commit, asked over Git: GitHub's API allows an address 60 anonymous
    requests an hour, which every Pantheon process and tool behind it shares."""
    with tempfile.TemporaryDirectory() as scratch:
        try:
            done = subprocess.run([*_git(), "ls-remote", "--exit-code", FEEDS["beta"], BETA_REF], cwd=scratch,
                                  env=_environment(Path(scratch)), stdin=subprocess.DEVNULL, capture_output=True,
                                  check=True, text=True, encoding="utf-8", timeout=15)
        except subprocess.CalledProcessError as exc:
            raise ValueError(f"Could not read the Pantheon beta branch: {exc.stderr.strip() or exc}") from exc
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise ValueError(f"Could not read the Pantheon beta branch: {exc}") from exc
    commit, _, ref = done.stdout.strip().partition("\t")
    if ref != BETA_REF:
        raise ValueError("Invalid Pantheon beta branch ref")
    return commit


def latest(name: str | None = None) -> Release:
    name = name or channel()
    if name == "beta":
        return Release.beta(_beta_commit())
    with httpx.Client(follow_redirects=True, timeout=15) as client:
        result = client.get(FEEDS[name], headers={"Cache-Control": "no-cache"})
        result.raise_for_status()
        data = result.json()
    candidate = Release.parse(data["buildId"], data["commit"])
    if candidate.is_beta:
        raise ValueError("Invalid stable release identity")
    return candidate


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
                 and (release.is_beta or not running_build or SHA.fullmatch(running_build)
                      or release.build[:13] >= running_build[:13]))
    return {"enabled": True, "running_commit": running, "running_version": version,
            "available": release.build if available else None,
            "commit": release.commit if available else None}


def inference_status():
    from hermes_cli._startup_fast import project_root_str
    from hermes_cli.version_info import get_code_identity

    identity = get_code_identity()
    source = Path(project_root_str())
    build = source.parent.name
    match = BUILD.fullmatch(build)
    sha = identity.get("sha")
    if build != sha and not (match and sha and sha.startswith(match[2])):
        build = None
    return runtime_notice(identity, _advertised_release(), build)


def release_root() -> Path:
    if sys.platform == "win32":
        data = Path(os.environ.get("LOCALAPPDATA") or Path.home() / "AppData" / "Local")
    else:
        data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    return data / "hermes-fork-runtime"


@contextmanager
def locked(root):
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (root / "update.lock").open("a+b") as lock:
        if sys.platform == "win32":
            import msvcrt

            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_LOCK, 1)
        else:
            import fcntl

            fcntl.flock(lock, fcntl.LOCK_EX)
        yield  # closing the file releases the lock on both hosts


def _valid_build(build):
    return isinstance(build, str) and (BUILD.fullmatch(build) or SHA.fullmatch(build))


def _entry(directory, name):
    if sys.platform == "win32":
        return directory / "venv" / "Scripts" / f"{name}.exe"
    return directory / "venv" / "bin" / name


def _read_selection(root):
    path = root / "selection.json"
    if not path.exists():
        return {"current": None, "previous": None}
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    for key in ("current", "previous"):
        if data[key] is not None and not _valid_build(data[key]):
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
    keys = ("PATH", "LANG", "LC_ALL", "SSL_CERT_FILE", "SSL_CERT_DIR", "SystemRoot", "WINDIR",
            "TEMP", "TMP", "COMSPEC", "PATHEXT", "ProgramFiles", "ProgramFiles(x86)")
    env = {key: os.environ[key] for key in keys if key in os.environ}
    scratch.mkdir(parents=True, exist_ok=True)
    # PM and Node must not pick up user cache, registry credentials or profile state.
    env.update(APPDATA=str(scratch / "appdata"), LOCALAPPDATA=str(scratch / "localappdata"),
               XDG_CONFIG_HOME=str(scratch / "config"), XDG_CACHE_HOME=str(scratch / "cache"))
    env.update(HOME=str(scratch), USERPROFILE=str(scratch), HERMES_HOME=str(scratch / "profile"),
               HERMES_RUNTIME_DIR=str(scratch / "tools"), HERMES_DISABLE_LAZY_INSTALLS="1",
               GIT_TERMINAL_PROMPT="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    return env


def _git():
    command = locate_command("git").command
    if not command:
        raise ValueError("Install Git and make it available on PATH before staging a fork runtime")
    return [*command, "-c", "credential.helper=", "-c", f"core.hooksPath={os.devnull}",
            "-c", "http.followRedirects=false", "-c", "http.lowSpeedLimit=1024",
            "-c", "http.lowSpeedTime=30", "-c", "protocol.allow=never",
            "-c", "protocol.https.allow=always"]


def _run(argv, cwd, env, *, read=False):
    # Version and Git probes are quick. Staging can compile dependencies on a cold machine.
    return subprocess.run(argv, cwd=cwd, env=env, check=True, text=True, encoding="utf-8",
                          stdout=subprocess.PIPE if read else None, timeout=60 if read else 3600).stdout


def _version(directory, env):
    source = directory / "source"
    version = tomllib.loads((source / "pyproject.toml").read_text(encoding="utf-8-sig"))["project"]["version"]
    output = _run([str(_entry(directory, "python")), "-I", "-c",
                   "from importlib.metadata import version; from pathlib import Path; import run_agent, fastapi; "
                   "assert Path(run_agent.__file__).resolve().is_relative_to(Path.cwd()); print(version('hermes-agent'))"],
                  source, env, read=True)
    if version not in output.splitlines():
        raise ValueError("Installed runtime version does not match the release source")
    return version


def _verified(root, build):
    if not _valid_build(build):
        raise ValueError("Invalid fork build ID")
    directory = root / "releases" / build
    receipt = json.loads((directory / "verified.json").read_text(encoding="utf-8-sig"))
    release = Release.parse(receipt["build"], receipt["commit"])
    if (release.build != build or not _entry(directory, "hermes").is_file()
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


def stage(root, release, *, on_phase=None):
    """Download and install ``release``. ``on_phase("installing")`` marks the end of the download."""
    Release.parse(release.build, release.commit)
    directory = root / "releases" / release.build
    with locked(root):
        if (directory / "verified.json").is_file():
            receipt = _verified(root, release.build)[1]
            if receipt["commit"] != release.commit:
                raise ValueError("Cached runtime commit does not match the checked commit")
            if on_phase:
                on_phase("installing")
            return receipt
        # The virtual environment's entry points use absolute paths. A staged release stays
        # at its permanent address and becomes usable only when its verified receipt exists.
        if directory.exists():
            abandoned = Path(tempfile.mkdtemp(prefix="interrupted-", dir=directory.parent))
            directory.rename(abandoned / directory.name)
        return _stage_candidate(directory, release, on_phase)


def _optional_extras(source: Path) -> list[str]:
    # An update or rollback can stage a tag predating subscription voice. Without ``mcp`` every
    # configured MCP server stays silently absent.
    with (source / "pyproject.toml").open("rb") as manifest:
        extras = tomllib.load(manifest).get("project", {}).get("optional-dependencies", {})
    return [arg for name in ("mcp", "pantheon-rtc") if name in extras for arg in ("--extra", name)]


def _stage_candidate(directory, release, on_phase=None):
    directory.mkdir(parents=True, mode=0o700)
    root = directory.parent.parent
    with tempfile.TemporaryDirectory() as scratch:
        scratch = Path(scratch)
        env = _environment(scratch)
        # The venv links to PM's Python. Retain that release's toolchain along
        # with its dependencies so later releases cannot invalidate rollback.
        env["HERMES_RUNTIME_DIR"] = str(directory / "tools")
        # PM can share downloads and seed tools from the selected release.
        env["HERMES_PM_ARTIFACT_CACHE"] = str(root / "cache" / "toolchains")
        current = _read_selection(root)["current"]
        if current and (root / "releases" / current / "verified.json").is_file():
            env["HERMES_PM_TOOLCHAIN_SEED"] = str(root / "releases" / current / "tools")
        source = directory / "source"
        source.mkdir()
        git = _git()
        _run([*git, "init", "--quiet", "--template="], source, env)
        ref = BETA_REF if release.is_beta else f"refs/tags/fork-{release.build}"
        _run([*git, "fetch", "--quiet", "--depth=1", "--no-tags", "--no-recurse-submodules",
              FORK + ".git", ref], source, env)
        commit = _run([*git, "rev-parse", "FETCH_HEAD^{commit}"], source, env, read=True).strip()
        if commit != release.commit:
            if release.is_beta:
                raise ValueError("The Pantheon beta branch moved since the check. Check again before staging.")
            raise ValueError("Fork tag commit does not match the release manifest")
        _run([*git, "checkout", "--quiet", "--detach", commit], source, env)
        # The source is here; the rest (toolchain, dependencies, dashboard) installs it.
        if on_phase:
            on_phase("installing")
        cache = root / "beta-cache" if release.is_beta else scratch / "cache"
        _run([sys.executable, "-m", "pm.build_env", "--source", str(source),
              "--out", str(directory / "venv"), "--extra", "web", *_optional_extras(source),
              *(["--extra", "pantheon-plugins"] if release.is_beta else []),
              "--cache", str(cache)], source, env)
        if release.is_beta:
            _stage_plugin_dependencies(directory, source, env, locked_only=True)
        else:
            _stage_plugin_dependencies(directory, source, env)
        _stage_dashboard(directory, source, env)
    with tempfile.TemporaryDirectory() as scratch:
        receipt = {**asdict(release), "version": _version(directory, _environment(Path(scratch)))}
    if not _entry(directory, "hermes").is_file():
        raise ValueError("Fork runtime executable is missing")
    _atomic_json(directory / "verified.json", receipt)
    return receipt


def _stage_plugin_dependencies(directory, source, env, *, locked_only=False):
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
    if locked_only:
        # Plugin selections may declare requirements outside uv.lock. Check them against
        # the built graph, so a profile cannot introduce a second unlocked install.
        _run([str(_entry(directory, "python")), "-I", "-c",
              "import json, sys; from importlib.metadata import version, PackageNotFoundError; "
              "from packaging.requirements import Requirement\n"
              "for raw in json.loads(sys.argv[1]):\n"
              "    req = Requirement(raw)\n"
              "    if req.marker and not req.marker.evaluate(): continue\n"
              "    try: found = version(req.name)\n"
              "    except PackageNotFoundError: found = None\n"
              "    if req.url or req.extras or not found or not req.specifier.contains(found, prereleases=True):\n"
              "        sys.exit(f'Beta lock does not cover enabled plugin requirement {req.name}. "
              "Disable the plugin for staging or use a beta commit that locks its dependencies.')",
              json.dumps(list(dict.fromkeys(requirements)))], source, env)
        return
    # Resolve tools in the release-owned store, with the same isolated build home.
    _run([str(_entry(directory, "python")), "-I", "-c",
          "import json, sys; from pathlib import Path; from pm.environment import managed_environment; "
          "environment = managed_environment(Path(sys.argv[1]), cache=Path(sys.argv[2]), explicit=True); "
          "environment.install_requirements(json.loads(sys.argv[3])); "
          "environment.check(Path(sys.argv[4]))",
          str(directory / "venv"), str(Path(env["HOME"]) / "cache"),
          json.dumps(list(dict.fromkeys(requirements))), str(source / "uv.lock")], source, env)


def _stage_dashboard(directory, source, env):
    _run([str(_entry(directory, "python")), "-I", "-c",
          "from pathlib import Path; from hermes_cli.source_build import source_build_env, "
          "prepare_source_dependencies, build_source_web; "
          "root = Path.cwd(); env = source_build_env(explicit=True); "
          "prepare_source_dependencies(root, ('ui-tui', 'web'), env=env, explicit=True); "
          "build_source_web(root, env=env)"], source, env)
    if not (source / "hermes_cli/web_dist/index.html").is_file():
        raise ValueError("Staged dashboard build is missing")


def activate(root, build=None, *, expected_selection=None):
    with locked(root):
        selection = _read_selection(root)
        if expected_selection is not None and selection != expected_selection:
            raise ValueError("The runtime selection changed while staging. Check again before applying.")
        target = build if build is not None else selection["previous"]
        _, receipt = _verified(root, target)
        if target != selection["current"]:
            _atomic_json(root / "selection.json", {"current": target, "previous": selection["current"]})
        return receipt


def _running_gateway_identity():
    from gateway.status import get_runtime_status_running_pid, read_runtime_status

    status = read_runtime_status() or {}
    if get_runtime_status_running_pid(status):
        return {"sha": status.get("code_sha"), "version": status.get("code_version")}
    return {}


def _selected_release(root):
    build = _read_selection(root)["current"]
    if build is None:
        return None
    receipt = json.loads((root / "releases" / build / "verified.json").read_text(encoding="utf-8-sig"))
    selected = Release.parse(receipt["build"], receipt["commit"])
    if selected.build != build:
        raise ValueError("Selected runtime identity does not match its receipt")
    return selected


def _handoff(build, name):
    foreground = ("For a foreground gateway, stop it and relaunch with "
                  "pantheon fork-runtime run -- gateway run, preserving its profile and launch arguments.")
    verify = (f"Reconnect and check again, or run pantheon fork-runtime --channel {name} check on the backend host. "
              "Confirm the running commit matches the selected commit.")
    if sys.platform == "win32":
        launcher = ("For a Scheduled Task or Startup launcher, stop the gateway and retarget the launcher to "
                    "the same fork-runtime run command before starting it again. For Pantheon local startup, "
                    "point --python at the selected release's venv\\Scripts\\python.exe.")
    else:
        launcher = (f"For the Linux gateway and dashboard user units, stop both and run "
                    f"pantheon fork-runtime services apply {build} in a terminal. "
                    "Start both units explicitly, then run pantheon fork-runtime services verify.")
    return [foreground, launcher, verify]


def check(root, name=None, *, running_identity=None):
    running = _running_gateway_identity() if running_identity is None else running_identity
    name = name or channel()
    return _check_release(root, name, latest(name), running)


def _check_release(root, name, release, running):
    selected = _selected_release(root)
    running_commit = running.get("sha")
    matches_running = running_commit == release.commit
    matches_selection = selected == release
    held = (selected is not None and not selected.is_beta and not release.is_beta
            and selected.build[:13] > release.build[:13])
    available = None if matches_running or matches_selection or held else release.build
    handoff_required = matches_selection and not matches_running
    if matches_running:
        message = f"The running backend matches the Pantheon {name} release."
    elif handoff_required:
        message = "The release is selected. Complete the launcher handoff and verify the running commit."
    elif held:
        message = "The Stable manifest predates the selected build. An older build requires explicit activation."
    else:
        message = "Stage and select the release on the backend host, then complete the launcher handoff."
    return {
        "current": selected.build if selected else None,
        "selected_commit": selected.commit if selected else None,
        "channel": name,
        "available": available,
        "commit": release.commit,
        "running_commit": running_commit,
        "running_version": running.get("version"),
        "message": message,
        "update_command": f"pantheon fork-runtime --channel {name} apply {available}" if available else None,
        "handoff_required": handoff_required,
        "handoff": _handoff(release.build, name) if available or handoff_required else [],
    }


def _checkout_update_status(root, running):
    """The update report for a source checkout that ``pantheon update`` maintains, or None.

    The one-command install leaves a git checkout with no staged release and no user services, so
    the release switcher could download a build but never start it, even one older than the checkout.
    """
    from hermes_cli.config import detect_install_method
    from hermes_cli.fork_runtime_update import cutover_problem, read_job
    from hermes_cli.source_check import check_for_updates

    if _selected_release(root) or detect_install_method() != "git" or not cutover_problem():
        return None
    behind = check_for_updates().get("behind")
    return {
        "running_commit": running.get("sha"), "running_version": running.get("version"),
        "available": None, "terminal_command": "pantheon update" if behind else None,
        "check_failed": behind is None, "job": read_job(root),
        "message": "Couldn't reach the update source. Try again later." if behind is None
                   else "Update this backend with pantheon update.",
    }


def runtime_update_status(name, stage=True):
    from hermes_cli.fork_runtime_update import auto_stage, newest_staged, read_job
    from hermes_cli.version_info import get_code_identity

    # This HTTP handler runs on the backend serving the client. Its cached startup
    # identity still describes that process after the release selection changes.
    running = get_code_identity()
    root = release_root().resolve()
    try:
        job = read_job(root)
        if job and job["state"] == "running" and job["channel"] == name:
            # Poll the local job without refetching the release feed every two seconds.
            candidate = Release.parse(job["build"], job["commit"])
            return {**_check_release(root, name, candidate, running), "job": job}
        if checkout := _checkout_update_status(root, running):
            return checkout
        status = check(root, name, running_identity=running)
        # Older desktops expect a detected release to download at once. Current ones pass
        # stage=False and download only when Update backend is pressed (start_stage).
        status["job"] = auto_stage(root, name, status) if stage else read_job(root)
        staged = newest_staged(root)
        status["staged"] = staged.build if staged and staged.commit != running.get("sha") else None
        status["can_restart"] = True  # this backend has POST .../fork-runtime/restart
        return status
    except (OSError, ValueError, KeyError, TypeError, httpx.HTTPError) as exc:
        return {"running_commit": running.get("sha"), "running_version": running.get("version"),
                "check_failed": True, "message": f"Could not check Pantheon {name}: {exc}",
                "job": read_job(root)}


def command(args):
    root = Path(args.root).expanduser().resolve() if args.root else release_root().resolve()
    try:
        name = getattr(args, "channel", None) or channel()
        if args.action == "check":
            result = check(root, name)
        elif args.action in ("stage", "apply"):
            selection = _read_selection(root) if args.action == "apply" else None
            release = latest(name)
            if args.build != release.build:
                raise ValueError("The feed changed. Check the release and choose the advertised build.")
            result = stage(root, release)
            if args.action == "apply":
                if latest(name) != release:
                    raise ValueError("The feed changed while staging. Check again before applying.")
                result = {**activate(root, release.build, expected_selection=selection),
                          "selection_only": True, "handoff": _handoff(release.build, name)}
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
            directory = root / "releases" / build
            executable = _entry(directory, "hermes")
            if not (directory / "verified.json").is_file():
                raise ValueError("Incomplete verified fork runtime")
            args_for_runtime = args.hermes_args[1:] if args.hermes_args[:1] == ["--"] else args.hermes_args
            env = os.environ.copy()
            env.pop("VIRTUAL_ENV", None)
            env.pop("PYTHONHOME", None)
            env.pop("PYTHONPATH", None)
            env["HERMES_PYTHON"] = str(_entry(directory, "python"))
            env["HERMES_INSTALL_STATE_DIR"] = str(directory / "install-state")
            env["PATH"] = os.pathsep.join((str(executable.parent), env.get("PATH", os.defpath)))
            if sys.platform == "win32":
                # Windows execve cannot preserve the launcher's wait/exit contract.
                # health: allow HX006 -- the foreground gateway must run until its operator stops it
                return subprocess.call([str(executable), *args_for_runtime], env=env)
            os.execve(executable, [str(executable), *args_for_runtime], env)
        print(json.dumps(result))
        return 0
    except (OSError, ValueError, KeyError, TypeError, EOFError, httpx.HTTPError, subprocess.SubprocessError) as exc:
        print(f"Fork runtime {args.action} failed: {exc}", file=sys.stderr)
        return 1


def build_parser(subparsers):
    import argparse
    parser = subparsers.add_parser("fork-runtime", help="Check and select a verified fork agent runtime")
    parser.add_argument("--root", help="Directory for isolated fork runtime releases")
    parser.add_argument("--channel", choices=sorted(FEEDS),
                        help="Release channel to read (default: the one chosen in Pantheon's Settings, else stable)")
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("check", help="Report the running gateway, selected build and available fork release")
    commands.add_parser("stage", help="Build and verify the named release").add_argument("build")
    commands.add_parser("apply", help="Build, verify and select the checked release for future launches").add_argument("build")
    commands.add_parser("activate", help="Select the named release for future launches").add_argument("build")
    commands.add_parser("rollback", help="Select the previous verified release")
    service = commands.add_parser("services", help="Point the two stopped Linux user services at a verified release")
    service_actions = service.add_subparsers(dest="service_action", required=True)
    service_actions.add_parser("apply", help="Confirm and update both stopped service definitions").add_argument("build")
    service_actions.add_parser("rollback", help="Confirm and restore the previous stopped service definitions")
    service_actions.add_parser("verify", help="Show running build evidence for both services")
    commands.add_parser("run", help="Launch the selected fork runtime").add_argument("hermes_args", nargs=argparse.REMAINDER)
    parser.set_defaults(func=command)
