"""Launch each real GPUI editor face at the current Windows display scale."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--scale", type=int, choices=(100, 125, 150), required=True)
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("Run on a Windows display at the requested scale")
    root = args.output.resolve() / str(args.scale)
    root.mkdir(parents=True, exist_ok=False)
    for face in ("geist", "variable", "segoe"):
        private = root / face
        private.mkdir()
        # The fixture needs Windows runtime paths, never the launcher’s provider credentials.
        env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR", "PATH", "PATHEXT", "COMSPEC")
               if key in os.environ}
        for name in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "HERMES_HOME",
                     "TEMP", "TMP", "XDG_CONFIG_HOME", "XDG_STATE_HOME"):
            folder = private / name
            folder.mkdir()
            env[name] = str(folder)
        observation = private / "observed.json"
        env.update(PARITY_TYPE_FACE=face, HERMES_GPUI_PARITY_FIXTURE="1",
                   PARITY_CONTENT=str(Path(__file__).resolve().parents[1] / "tests/fixtures/parity/content.json"))
        print(f"Capture the client at native resolution as {face}.png, then close it.", flush=True)
        proc = subprocess.Popen([str(args.binary.resolve()), "--fixture", "--state-dir", str(private),
                                 "--observe-fixture", str(observation), "--python", sys.executable],
                                cwd=private, env=env)
        seen = False
        while proc.poll() is None:
            time.sleep(.2)
            try:
                frame = json.loads(observation.read_text(encoding="utf-8"))
                state = frame["anchors"]["editor-state/draft"]["text"]
                text = frame["anchors"]["draft"]["text"]
            except (OSError, KeyError, ValueError):
                continue
            if not seen and frame["state"]["boot"] == "ready" and text:
                if round(state["scale"] * 100) != args.scale:
                    raise RuntimeError(f"Wrong scale {state['scale']}. Close the client and check the display.")
                print(state["family"], text["faces"], state["caretXY"], flush=True)
                (private / "sample.json").write_text(json.dumps(frame, indent=2), encoding="utf-8")
                seen = True
        if not seen:
            raise RuntimeError(f"No editor observation for {face}, exit {proc.returncode}")


if __name__ == "__main__":
    main()
