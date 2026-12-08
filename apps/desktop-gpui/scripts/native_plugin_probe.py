#!/usr/bin/env python3
"""Exercise compiled plugins through real GPUI controls on a PRIVATE Xvfb.

No attach/start mode, installed plugins, user home, or model requests are used.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from types import SimpleNamespace

from parity_driver import X11, Window, apply_rect


def expose(window,name):
    """Scroll only the private fixture's current native surface until a control paints."""
    for _ in range(150):
        frame=window.read()
        anchor=frame and frame["anchors"].get(name)
        direction=5
        if anchor:
            _left,top,_right,bottom=apply_rect(anchor)
            if 140<=top<820 and (bottom<=900 or bottom-top>740):
                return
            if top<140:
                direction=4
        window.ids.move_in_client(window.window,1080,600)
        for _ in range(1):
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display,direction,True,0)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display,direction,False,0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.06)
    raise RuntimeError("Could not scroll to "+name)


def capture(window,path):
    window.ids.move(0,0)
    time.sleep(0.1)
    window.png(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--python", type=Path, required=True)
    parser.add_argument("--portal-assets", type=Path)
    parser.add_argument("--on-private-gamescope", action="store_true")
    parser.add_argument("--compositor-command", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    root = Path(__file__).resolve().parents[3]
    private = out / "private"
    private.mkdir(mode=0o700)
    for folder in ("home", "config", "cache", "data", "state", "runtime", "tmp"):
        (private / folder).mkdir(mode=0o700)
    xvfb = None
    display_log = (out / "display.log").open("wb")
    if args.on_private_gamescope:
        if os.environ.get("PARITY_PRIVATE_DISPLAY") != "1" or not os.environ.get("GAMESCOPE_WAYLAND_DISPLAY"):
            raise RuntimeError("a private Gamescope launcher must own this display")
        display = os.environ["DISPLAY"].removeprefix(":")
    else:
        read_fd, write_fd = os.pipe()
        xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(write_fd), "-screen", "0", "1600x1200x24", "-nolisten", "tcp"], pass_fds=(write_fd,), stdout=display_log, stderr=display_log)
        os.close(write_fd)
        display = os.read(read_fd, 32).decode().strip()
        os.close(read_fd)
    env = {"PATH": os.environ["PATH"], "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC",
           "DISPLAY": f":{display}", "HOME": str(private / "home"), "TMPDIR": str(private / "tmp"),
           "HERMES_HOME": str(private / "home" / "hermes"),
           "PARITY_NATIVE_PLUGIN_STATE": str(private / "board-state.json"),
           "PARITY_NATIVE_PLUGIN_FIXTURES": str(root / "apps/desktop-gpui/tests/fixtures"),
           "PARITY_CONTENT": str(root / "tools/gpui-parity/fixtures/content.json")}
    for key, folder in (("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache"), ("XDG_DATA_HOME", "data"), ("XDG_STATE_HOME", "state"), ("XDG_RUNTIME_DIR", "runtime")):
        env[key] = str(private / folder)
    if args.on_private_gamescope:
        for key in ("XDG_RUNTIME_DIR", "GAMESCOPE_WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
            if key in os.environ:
                env[key] = os.environ[key]
    # All subsequent subprocesses inherit only synthetic state and this display.
    os.environ.clear()
    os.environ.update(env)
    x11 = None
    try:
        x11 = X11()
        extra = ["--python", str(args.python.resolve())]
        if args.portal_assets:
            extra += ["--portal-assets", str(args.portal_assets.resolve())]
        runner = SimpleNamespace(binary=args.binary.resolve(), extra=extra, x11=x11,
                                 private=private, contract={"viewports": {"wide": [1440, 1000]}},
                                 compositor=[str(args.compositor_command.resolve())] if args.compositor_command else None)
        with Window(runner) as window:
            frame = window.wait(lambda f: f["state"]["boot"] in ("ready", "welcome"), "fixture not ready")
            if frame["state"]["boot"] == "welcome":
                window.ids.key("Escape")
                window.ready()
            window.click("stored:fixture-seed", from_edge=(18,20))
            window.wait(lambda f: bool(f["state"]["nativePlugins"]) and any(v["resource"] == "7f3a09bc" and not v["loading"] for v in f["state"]["nativePlugins"]), "fixture board did not load")
            time.sleep(0.3)
            capture(window,out / "genui-transcript.png")
            (out / "genui-transcript.json").write_text(json.dumps(window.read()),encoding="utf-8")
            for plugin, surface, name in (("hermes-genui", "today", "genui-page"), ("quota", "page", "quota"), ("hermes-memory-ui", "page", "memory"), ("contract-probe", "page", "plugin-page")):
                if plugin=="hermes-genui":
                    window.ids.key("k","Control_L")
                    window.state(overlay="palette")
                    window.ids.type_ascii("Open board")
                    window.ids.key("Return")
                else:
                    window.click(f"native-nav/{plugin}/{surface}")
                window.state(overlay="native-plugin")
                window.wait(lambda f: any(v["plugin"] == plugin and not v["loading"] for v in f["state"]["nativePlugins"]), f"{plugin} not loaded")
                time.sleep(0.25)
                capture(window,out / f"{name}.png")
                (out / f"{name}.json").write_text(json.dumps(window.read()),encoding="utf-8")
                if plugin=="hermes-genui":
                    board=json.loads((root/"apps/desktop-gpui/tests/fixtures/genui/all-blocks.json").read_text(encoding="utf-8-sig"))
                    for i,block in enumerate(board["blocks"]):
                        expose(window,f"plugin-node/{i}")
                        capture(window,out/f"genui-{i:02d}-{block['type']}.png")
                    expose(window,"plugin-control/4/tick0")
                    window.click("plugin-control/4/tick0")
                    expose(window,"plugin-control/4/send")
                    window.click("plugin-control/4/send")
                    window.wait(lambda f:any(role=="user" and "Selected rows:" in text for role,text in f["state"]["messages"]),"table selection was not sent")
                    expose(window,"plugin-control/17/0")
                    window.click("plugin-control/17/0")
                    expose(window,"plugin-control/15/0")
                    window.click("plugin-control/15/0")
                    window.wait(lambda f:any(role=="user" and text=="Analyze TCS: last 4 quarters" for role,text in f["state"]["messages"]),"action prompt was not sent")
                    expose(window,"plugin-control/23/field/0/1")
                    window.click("plugin-control/23/field/0/1")
                    expose(window,"plugin-input/23/field/1")
                    window.click("plugin-input/23/field/1")
                    window.ids.key("a","Control_L")
                    window.ids.type_ascii("18")
                    expose(window,"plugin-control/23/submit")
                    window.click("plugin-control/23/submit")
                    window.wait(lambda f:any(v["plugin"]=="hermes-genui" and v["surface"]=="board" and v["saved"].get("23",{}).get("sent") is True for v in f["state"]["nativePlugins"]),"form submit was not recorded")
                    (out/"interactions.json").write_text(json.dumps(window.read()),encoding="utf-8")
                window.ids.key("Escape")
                window.ready()
            window.click("session-appearance/fixture-seed")
            window.state(overlay="native-plugin")
            time.sleep(0.25)
            capture(window,out / "appearance.png")
            (out / "appearance.json").write_text(json.dumps(window.read()),encoding="utf-8")
            window.ids.key("Escape")
            window.ready()
            window.ids.key("k", "Control_L")
            window.ids.type_ascii("Probe: open workspace")
            window.ids.key("Return")
            window.wait(lambda f: "plugin-workspace" in f["anchors"], "native workspace did not mount")
            time.sleep(0.25)
            capture(window,out / "plugin-workspace.png")
            (out / "plugin-workspace.json").write_text(json.dumps(window.read()),encoding="utf-8")
        print("Captured native plugin surfaces", flush=True)
    finally:
        if x11:
            x11.close()
        if xvfb:
            xvfb.terminate()
            xvfb.wait(timeout=5)
        display_log.close()


if __name__ == "__main__":
    main()
