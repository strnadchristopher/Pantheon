#!/usr/bin/env python3
"""Run a parity producer on a fresh X11 display and private session bus."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from parity import CONTRACT, validate_bundle

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
DESKTOP = REPO / "apps/desktop"


def environment(env):
    font_list = subprocess.check_output(["fc-list", "--format", "%{file}\n"], env=env, timeout=30)
    paths = sorted(set(font_list.splitlines()))
    if not paths:
        raise ValueError("Fontconfig reports no usable fonts")
    digest = hashlib.sha256()
    for path in paths:
        if not path.startswith((b"/usr/share/fonts/", b"/usr/local/share/fonts/")):
            raise ValueError("X11 parity requires system-only Fontconfig fonts")
        digest.update(path + b"\0")
        digest.update(hashlib.sha256(Path(os.fsdecode(path)).read_bytes()).digest())
    return {
        "os": "linux",
        "arch": {"x86_64": "x64", "aarch64": "arm64"}[platform.machine()],
        "display": "x11", "locale": "en-US", "timezone": "UTC",
        "scale": 1, "motion": "reduce", "fontsSha256": digest.hexdigest(),
    }


def node_entry():
    driver = DESKTOP / "node_modules/@playwright/test/cli.js"
    dist = DESKTOP / "dist/electron-main.mjs"
    electron = DESKTOP / "node_modules/electron/dist/electron"
    if not driver.is_file() or not electron.is_file() or not dist.is_file():
        raise ValueError("Archie requires the frozen workspace dependencies and apps/desktop/dist/electron-main.mjs")
    result = subprocess.run(
        ["node", "-e", "if (+process.versions.node.split('.')[0] < 26) process.exit(1); require('node:sqlite')"],
        capture_output=True,
        check=False,
        timeout=30,
    )
    if result.returncode:
        raise ValueError("Archie requires the workspace’s Node >=26 with node:sqlite on PATH")
    return ["node", str(driver), "test", "--config", str(HERE / "playwright.config.mjs")]


def run(args):
    if args.scene and args.producer != "electron":
        raise ValueError("Focused capture is for the Electron reference")
    git = {"PATH": os.defpath, "GIT_OPTIONAL_LOCKS": "0", "GIT_NO_LAZY_FETCH": "1"}
    head = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=REPO, env=git, text=True, encoding="utf-8", timeout=30,
    ).strip()
    if head != CONTRACT["base"]:
        raise ValueError(f"Expected Desktop base {CONTRACT['base']}, got {head}")
    if args.producer == "electron":
        cmd = node_entry()
        tracked = subprocess.check_output(
            ["git", "diff", "HEAD", "--name-only", "--", "apps/desktop", "apps/shared", "pnpm-lock.yaml"],
            cwd=REPO, env=git, text=True, encoding="utf-8", timeout=30,
        )
        if tracked:
            raise ValueError("Desktop input files differ from the committed reference base")
    else:
        if not args.command:
            raise ValueError("Supply the native producer executable and arguments after --")
        cmd = args.command[1:] if args.command[0] == "--" else args.command
    output = args.output.resolve()
    if REPO not in output.parents or ".git" in output.relative_to(REPO).parts:
        raise ValueError("Use a new output directory inside this worktree")
    if output.exists():
        raise ValueError("Output directory already exists")
    if sys.platform != "linux":
        raise ValueError("This capture contract requires Linux/X11")
    # Resolving bin/python through the venv symlink discards the environment's dependencies.
    python = str(args.python.absolute()) if args.python else None
    for program in ("dbus-run-session", "dbus-send", "xvfb-run", "Xvfb", "xauth", "magick", "fc-list"):
        if not shutil.which(program):
            raise ValueError(f"Capture dependency missing: {program}")
    if args.producer == "electron" and (not python or not os.access(python, os.X_OK)):
        raise ValueError("Pass --python /absolute/path/to/the/provisioned/Hermes/Python")
    # Chromium appends scoped_dirXXXXXX/SingletonSocket to TMPDIR; a nested
    # checkout can exceed the Linux AF_UNIX path limit before any scene runs.
    with tempfile.TemporaryDirectory(prefix="gp-", dir=os.environ.get("PARITY_TMP_ROOT", HERE)) as private:
        if len(os.fsencode(private + '/tmpdir/scoped_dirXXXXXX/SingletonSocket')) >= 108:
            raise ValueError('Set PARITY_TMP_ROOT to a short, owned scratch directory')
        paths = {key: str(Path(private) / key.lower()) for key in (
            "HOME", "TMPDIR", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR",
        )}
        for directory in paths.values():
            Path(directory).mkdir(mode=0o700)
        env = {
            **paths,
            "PATH": os.environ.get("PATH", os.defpath),
            "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC", "LANGUAGE": "en_US",
            "XDG_SESSION_TYPE": "x11", "GDK_SCALE": "1", "QT_SCALE_FACTOR": "1",
            "LIBGL_ALWAYS_SOFTWARE": "1", "NO_COLOR": "1", "CI": "1",
            "GIT_NO_LAZY_FETCH": "1", "NODE_USE_ENV_PROXY": "1",
            "http_proxy": "http://127.0.0.1:1", "https_proxy": "http://127.0.0.1:1",
            "all_proxy": "http://127.0.0.1:1", "no_proxy": "localhost,127.0.0.1,::1",
            "HERMES_E2E_CORE_ROOT": private,
            "HERMES_HOME": str(Path(paths["HOME"]) / ".hermes"),
            "PARITY_OUTPUT": str(output),
            "PARITY_CONTRACT": str(HERE / "fixtures/scenes.json"),
            "PARITY_CONTENT": str(HERE / "fixtures/content.json"),
            "PARITY_PRIVATE": private,
        }
        if python:
            env["HERMES_E2E_PYTHON"] = python
        manifest = {
            "schema": CONTRACT["schema"], "base": CONTRACT["base"],
            "producer": args.producer, "environment": environment(env),
        }
        if args.scene:
            env["PARITY_SCENE"] = args.scene
            manifest["scene"] = args.scene
        output.mkdir(mode=0o700)
        (output / "run.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        result = subprocess.run(
            ["dbus-run-session", "--", "xvfb-run", "-a", "-s",
             "-screen 0 1600x1400x24 -dpi 96 -nolisten tcp", *cmd],
            env=env, cwd=DESKTOP if args.producer == "electron" else REPO, check=False,
        )
        if result.returncode:
            raise ValueError(f"{args.producer} exited {result.returncode}; partial frames retained in {output}")
        validate_bundle(output, args.producer, scene=args.scene)
        if args.scene:
            print(f"Captured focused Electron scene {args.scene} in {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--python", type=Path)
    parser.add_argument("--scene", choices=CONTRACT["scenes"], help="capture one Electron scene for diagnosis")
    parser.add_argument("producer", choices=["electron", "native"])
    parser.add_argument("output", type=Path)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.command and args.producer == "electron":
        parser.error("Put Electron options before the producer and output")
    try:
        run(args)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Capture failed: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
