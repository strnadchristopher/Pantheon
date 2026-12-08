#!/usr/bin/env python3
"""Build pinned GPUI 0.2.2 for Windows from Linux, including its HLSL shaders.

The published GPUI build script gates Windows shader generation on the *host* OS.
Use a disposable source overlay for that build-script-only correction, leaving
the Cargo registry, source checkout and native Windows CI build unchanged.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import urllib.request
import zipfile
from pathlib import Path

APP = Path(__file__).resolve().parents[1]
REPO = APP.parents[1]
SDK_VERSION = "10.0.26100.9457"
SDK_SHA256 = "1c8b332abba402808880ddba4d70e663f834ded44cf4771a2c191e9485e7cdcd"


def sdk_tools(stage: Path) -> Path:
    tools = stage / "sdk"
    tools.mkdir(parents=True, exist_ok=True)
    archive = tools / "sdk.nupkg"
    if not archive.exists():
        package = "microsoft.windows.sdk.cpp"
        url = f"https://api.nuget.org/v3-flatcontainer/{package}/{SDK_VERSION}/{package}.{SDK_VERSION}.nupkg"
        with urllib.request.urlopen(url, timeout=60) as response, archive.open("wb") as output:
            shutil.copyfileobj(response, output)
    digest = hashlib.sha256()
    with archive.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != SDK_SHA256:
        raise ValueError("Windows SDK archive checksum mismatch")
    with zipfile.ZipFile(archive) as package:
        compilers = [p for p in package.namelist() if p.endswith("/fxc.exe") and "/x64/" in p.lower()]
        if len(compilers) != 1:
            raise ValueError("expected exactly one SDK x64 shader compiler")
        directory = compilers[0].rsplit("/", 1)[0]
        for name in ("fxc.exe", "d3dcompiler_47.dll"):
            (tools / name).write_bytes(package.read(f"{directory}/{name}"))
    return tools


def overlay(stage: Path) -> Path:
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--filter-platform", "x86_64-pc-windows-msvc", "--format-version", "1", "--manifest-path", str(APP / "Cargo.toml")],
        encoding="utf-8", errors="strict",
        timeout=120,
    ))
    source = Path(next(p["manifest_path"] for p in metadata["packages"] if p["name"] == "gpui" and p["version"] == "0.2.2")).parent
    gpui = stage / "gpui"
    app = stage / "apps/desktop-gpui"
    if app.exists():
        shutil.rmtree(app)
    shutil.copytree(source, gpui, dirs_exist_ok=True,
                    ignore=shutil.ignore_patterns("build.rs", "Cargo.toml", "gpui.rc"))
    shutil.copytree(APP, app, ignore=shutil.ignore_patterns("target", ".lane", "__pycache__"))
    desktop = stage / "apps/desktop"
    if not desktop.exists():
        desktop.symlink_to(APP.parent / "desktop", target_is_directory=True)
    build = gpui / "build.rs"
    code = (source / "build.rs").read_text(encoding="utf-8-sig")
    host_gate = '#[cfg(target_os = "windows")]\n            windows::build();'
    module_gate = '#[cfg(target_os = "windows")]\nmod windows {'
    if code.count(host_gate) != 1 or code.count(module_gate) != 1:
        raise ValueError("GPUI shader build changed; review the cross-build correction")
    code = code.replace(host_gate, "windows::build();").replace(module_gate, "mod windows {")
    write_changed(build, code)
    # LLVM-RC resolves nested resource filenames relative to its preprocessed
    # output, whereas rc.exe resolves this path relative to the crate root.
    resource = gpui / "resources/windows/gpui.rc"
    rc = (source / "resources/windows/gpui.rc").read_text(encoding="utf-8-sig")
    rc = rc.replace("resources/windows/gpui.manifest.xml", str(gpui / "resources/windows/gpui.manifest.xml"))
    write_changed(resource, rc)
    manifest = (source / "Cargo.toml").read_text(encoding="utf-8-sig")
    write_changed(gpui / "Cargo.toml", manifest + '\n[build-dependencies.embed-resource]\nversion = "=3.0.12"\n')
    with (app / "Cargo.toml").open("a", encoding="utf-8") as manifest:
        manifest.write(f'\n[patch.crates-io]\ngpui = {{ path = {json.dumps(str(gpui))} }}\n')
    lock = app / "Cargo.lock"
    packages = lock.read_text(encoding="utf-8-sig").split("[[package]]")
    for i, package in enumerate(packages):
        if package.startswith('\nname = "gpui"\n'):
            packages[i] = re.sub(r'^(source|checksum) = .*\n', "", package, flags=re.MULTILINE)
    lock.write_text("[[package]]".join(packages), encoding="utf-8")
    return app


def write_changed(path: Path, text: str) -> None:
    if not path.exists() or path.read_text(encoding="utf-8-sig") != text:
        path.write_text(text, encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("check", "build"))
    parser.add_argument("--jobs", type=int, default=2)
    args = parser.parse_args()
    if not shutil.which("wine"):
        parser.error("Wine is required for the isolated Microsoft shader compiler")
    stage = REPO / ".lane/windows-cross"
    stage.mkdir(parents=True, exist_ok=True)
    tools = sdk_tools(stage)
    app = overlay(stage)
    env = {**os.environ, "GPUI_FXC_PATH": str(APP / "scripts/fxc-wine"),
           "PANTHEON_WINDOWS_SDK": str(tools), "WINEPREFIX": str(stage / "wine"),
           "CARGO_TARGET_DIR": str(APP / "target")}
    command = ["cargo", "xwin", args.command, "--locked", "--target", "x86_64-pc-windows-msvc",
               "--manifest-path", str(app / "Cargo.toml"), "--jobs", str(args.jobs)]
    if args.command == "build":
        command.append("--release")
    subprocess.run(command, env=env, check=True, timeout=5400)


if __name__ == "__main__":
    main()
