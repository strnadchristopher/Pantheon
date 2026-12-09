#!/usr/bin/env python3
"""Build the surface inventory from the pinned Git tree, without modifying Git state."""
import json
import os
import re
import subprocess
from pathlib import Path

from parity import CONTRACT

HERE = Path(__file__).resolve().parent
BASE = CONTRACT["base"]
DESKTOP = "apps/desktop/"
SRC = DESKTOP + "src/"


def git(*args):
    return subprocess.check_output(
        ["git", *args], cwd=HERE,
        env={"PATH": os.defpath, "GIT_OPTIONAL_LOCKS": "0", "GIT_NO_LAZY_FETCH": "1"},
        text=True, encoding="utf-8",
    )


def source(path):
    return git("show", f"{BASE}:{path}")


def matches(path, pattern):
    return [{"line": line_no, "source": line.strip()}
            for line_no, line in enumerate(source(path).splitlines(), 1) if re.search(pattern, line)]


def inventory():
    files = git("ls-tree", "-r", "--full-tree", "--name-only", BASE, "--",
                DESKTOP, "website/docs/developer-guide/desktop-plugin-sdk.md").splitlines()
    app = SRC + "app/"
    settings = app + "settings/"
    route_file = app + "routes.ts"
    definitions = [
        (route_file, r"\b.*_ROUTE(?:_PREFIX)? =|\{ id:|OVERLAY_VIEWS"),
        (SRC + "app/settings/settings-manifest.ts", r"\bid:|\btitle:|\bavailable:"),
        (SRC + "sdk/index.ts", r"^export "),
        (SRC + "sdk/areas.ts", r"^export "),
        (SRC + "themes/presets.ts", r"export const .*Theme|\bname:|\bBUILTIN_THEMES\b"),
        (SRC + "themes/walglass.ts", r"^export "),
        (SRC + "features/tiling/controls.tsx", r"aria-label|Save workspace|menuitem"),
        (SRC + "contrib/__fixtures__/contract-probe/plugin.js", r"area:|ctx\.(register|i18n)|host\."),
        (DESKTOP + "electron/preload.ts", r"^  [A-Za-z].*:|exposeInMainWorld"),
    ]
    sdk = [file for file in files if file.startswith(SRC + "sdk/") or file.endswith("/desktop-plugin-sdk.md")]
    return {
        "base": BASE,
        "requiredScenes": list(CONTRACT["scenes"]),
        "definitions": {file: matches(file, pattern) for file, pattern in definitions},
        "rendererRoutes": [file for file in files if file.startswith(app) and
                           re.search(r"/(index|[^/]+-page|[^/]+-overlay|[^/]+-view)\.tsx$", file)],
        "rendererSurfaceSources": [file for file in files if file.startswith(SRC) and
                                  file.endswith(".tsx") and not re.search(r"\.(test|fixture)\.tsx$", file)],
        "settingsSources": [file for file in files if file.startswith(settings) and not file.endswith(".test.tsx")],
        "layoutSources": [file for file in files if file.startswith((SRC + "features/tiling/", SRC + "components/pane-shell/"))],
        "themeSources": [file for file in files if file.startswith(SRC + "themes/")],
        "pluginSources": [file for file in files if file.startswith((SRC + "plugins/", SRC + "contrib/"))],
        "sdkSources": sdk,
        "nativeShellSources": [file for file in files if file.startswith(DESKTOP + "electron/")],
        "desktopE2Es": [file for file in files if file.startswith(DESKTOP + "e2e/") and file.endswith(".spec.ts")],
        "forkHistory": git("log", "--first-parent", "--format=%h %s", f"ec27e0e874c..{BASE}",
                           "--", f":(top){DESKTOP}").splitlines()
    }


if __name__ == "__main__":
    print(json.dumps(inventory(), indent=2))
