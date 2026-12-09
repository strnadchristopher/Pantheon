"""Exercise the fork's bundled tools, bridge and HTTP reader in a fresh backend process."""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import zipfile


def verify_board_copies(home):
    """Two profile islands in one process can reuse both a board ID and a session ID."""
    from importlib import import_module
    from unittest.mock import patch

    from agent.runtime_scope import bind_profile_scope

    store = import_module("plugins.hermes-genui.core.store")
    drawn = import_module("plugins.hermes-genui.core.drawn")
    surface = import_module("plugins.hermes-genui.core.surface")
    photos = import_module("plugins.hermes-genui.tools.photos")
    session = "fixture-session"
    board = "01234567"
    profiles = [home, home / "profiles" / "copy"]
    for index, profile in enumerate(profiles):
        with bind_profile_scope(profile, hydrate_secrets=False):
            blocks = [{"type": "callout", "text": f"fixture {index}"}]
            with patch.object(store.secrets, "token_hex", return_value=board):
                assert store.save(blocks) == board
            store.update(board, [{"type": "callout", "text": f"revision {index}"}])
            store.save_state(board, {"0": [index]})
            drawn.note(session, board, ready=bool(index))
            surface.note_platform(session, "cli" if index else "desktop")
            with patch.object(photos, "_search", return_value=[{"caption": f"fixture {index}"}]):
                assert photos.find("fixture", api_key="", keys={}) == [{"caption": f"fixture {index}"}]

    for index, profile in reversed(list(enumerate(profiles))):
        with bind_profile_scope(profile, hydrate_secrets=False):
            assert store.load_state(board) == {"0": [index]}
            assert store.load(board)["blocks"][0]["text"] == f"revision {index}"
            assert store.blocks_of(store.load_versions(board)[0]["board"])[0]["text"] == f"fixture {index}"
            assert drawn.take_marked(session) == [(board, bool(index))]
            assert surface.can_draw(session_id=session) == (index == 0)
            with patch.object(photos, "_search", side_effect=AssertionError("expected a cache hit")):
                assert photos.find("fixture", api_key="", keys={}) == [{"caption": f"fixture {index}"}]


def probe(case):
    import asyncio
    import re

    from fastapi import FastAPI
    import httpx
    from hermes_cli.config import load_config
    from hermes_cli.plugins_discovery import _get_disabled_plugins, _get_enabled_plugins
    from hermes_cli.web_server_dashboard import _discover_dashboard_plugins, _mount_one_plugin_api
    from tools.calls import handle_function_call
    from tools.registry import registry
    from tools.toolsets import _get_platform_tools

    home = Path(os.environ["HERMES_HOME"])
    if case == "board-copies":
        verify_board_copies(home)
        return

    app = FastAPI()
    plugin = next(p for p in _discover_dashboard_plugins() if p["name"] == "hermes-genui")
    mounted = _mount_one_plugin_api(app, plugin, _get_enabled_plugins() or set(), _get_disabled_plugins())
    assert not (home / "shadow-loaded").exists()
    if case != "clean":
        assert registry.get_entry("show_blocks") is None
        assert not mounted
        return

    assert mounted
    config = load_config()
    assert config["tools"]["tool_search"]["enabled"] == "auto"
    toolsets = sorted(_get_platform_tools(config, "cli"))
    assert "hermes_genui" in toolsets
    block = {"type": "callout", "tone": "tip", "text": "Board from the fork backend"}
    result = handle_function_call("tool_call", {"name": "show_blocks", "arguments": {"blocks": [block]}},
                                  session_id="genui-smoke", enabled_toolsets=toolsets)
    tag = re.search(r'::blocks\{id="([0-9a-f]{8})"\}', result)
    assert tag, result
    foreign = home / "profiles" / "other" / "plugin-data" / "hermes-genui" / "blocks"
    foreign.mkdir(parents=True)
    # Choose a different, valid address even if the random draw used the fixture's first id.
    foreign_id = "00000000" if tag[1] != "00000000" else "00000001"
    (foreign / f"{foreign_id}.json").write_text("[]", encoding="utf-8")

    async def read_board():
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app), base_url="http://test") as client:
            missing = await client.get(f"/api/plugins/hermes-genui/blocks/{foreign_id}")
            assert missing.status_code == 404
            return await client.get(f"/api/plugins/hermes-genui/blocks/{tag[1]}")

    response = asyncio.run(read_board())
    assert response.status_code == 200, response.text
    assert response.json()["blocks"] == [block]
    assert not (home / "cron" / "jobs.json").exists()
    assert not (home / "plugin-data" / "hermes-genui" / "assistant").exists()


def verify_home(tmp_path, case):
    home = tmp_path / "hermes"
    home.mkdir()
    if case == "disabled":
        (home / "config.yaml").write_text("plugins:\n  disabled: [hermes-genui]\n", encoding="utf-8")
    if case == "collision":
        shadow = home / "plugins" / "hermes-genui"
        shadow.mkdir(parents=True)
        (shadow / "plugin.yaml").write_text("name: hermes-genui\nversion: '0.1'\n", encoding="utf-8")
        marker = f"from pathlib import Path\nPath({str(home / 'shadow-loaded')!r}).touch()\n"
        (shadow / "__init__.py").write_text(marker, encoding="utf-8")
        dashboard = shadow / "dashboard"
        dashboard.mkdir()
        (dashboard / "manifest.json").write_text('{"name":"hermes-genui","api":"plugin_api.py"}', encoding="utf-8")
        (dashboard / "plugin_api.py").write_text(marker, encoding="utf-8")
    root = Path(__file__).resolve().parents[2]
    env = {key: os.environ[key] for key in ("PATH", "SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update({
        "HOME": str(tmp_path), "USERPROFILE": str(tmp_path), "HERMES_HOME": str(home),
        "HERMES_DISABLE_LAZY_INSTALLS": "1", "HERMES_PLATFORM": "desktop", "PYTHONPATH": str(root),
    })
    # Keep the public entry point isolated even when invoked with command-line arguments.
    import_probe = "import runpy, sys; runpy.run_path(sys.argv[1])['probe'](sys.argv[2])"
    subprocess.run([sys.executable, "-c", import_probe, __file__, case], check=True, cwd=tmp_path, env=env, timeout=120)


# SHA-256 of the adapted artifact recorded in plugins/hermes-genui/FORK.md.
RENDERER_SHA256 = "7a9ae99006a9218fd93e124ea87761d6fe85008b2c6c030e624fd8601bd63aac"


def verify_archive(archive):
    root = Path(__file__).resolve().parents[2]
    plugin = root / "plugins" / "hermes-genui"
    expected = {
        f"resources/plugins/hermes-genui/{file.relative_to(plugin).as_posix()}": file
        for file in plugin.rglob("*")
        if file.is_file() and "__pycache__" not in file.parts and file.suffix != ".pyc"
    }
    for name in ("install.sh", "install.ps1"):
        expected[f"resources/fork-bootstrap/scripts/{name}"] = root / "scripts" / name

    renderer = plugin / "desktop" / "plugin.js"
    checked = set()

    def check(name, read):
        if name in checked:
            raise ValueError(f"{archive}: duplicate resource {name}")
        source = expected.pop(name, None)
        if source is None:
            return
        checked.add(name)
        data = read()
        if data != source.read_bytes():
            raise ValueError(f"{archive}: content mismatch for {name}")
        if source == renderer and hashlib.sha256(data).hexdigest() != RENDERER_SHA256:
            raise ValueError(f"{archive}: renderer differs from the reviewed isolation adaptation")

    if zipfile.is_zipfile(archive):
        with zipfile.ZipFile(archive) as package:
            for member in package.infolist():
                check(member.filename.removeprefix("./"), lambda: package.read(member))
    else:
        with tarfile.open(archive, "r|*") as package:
            for member in package:
                if member.isfile():
                    check(member.name.removeprefix("./"), lambda: package.extractfile(member).read())
    if expected:
        raise ValueError(f"{archive}: missing {', '.join(sorted(expected))}")
    print(f"{archive}: reviewed resources passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, action="append", help="also verify resources in a fork release tar or zip")
    args = parser.parse_args()
    for case in ("clean", "disabled", "collision", "board-copies"):
        with tempfile.TemporaryDirectory() as tmp:
            verify_home(Path(tmp), case)
        print(f"{case}: passed", flush=True)
    for archive in args.archive or []:
        verify_archive(archive)
