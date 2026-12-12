"""Exercise the publisher's native GPUI feed without contacting GitHub."""
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/desktop-fork/release_manifest.py"
COMMIT = "a" * 40
BUILD = "20261208.1200-aaaaaaaaaaaa"


def archives(directory):
    for suffix in ("linux-x64.tar.gz", "win32-x64.zip"):
        (directory / f"Hermes-gpui-{BUILD}-{suffix}").write_bytes(f"gpui/{suffix}".encode())


def test_real_manifest_entrypoint_writes_both_native_hashes_and_sizes(tmp_path):
    archives(tmp_path)
    subprocess.run([sys.executable, str(SCRIPT), str(tmp_path), COMMIT, "owner/fork"], check=True)
    manifest = json.loads((tmp_path / "latest.json").read_text(encoding="utf-8-sig"))
    assert manifest["buildId"] == BUILD
    assert manifest["commit"] == COMMIT
    # No Electron keys: installed Electron fork builds read linux-x64 / win32-x64, find neither and
    # stay on the build they have (they never see a release they could try to install).
    assert set(manifest["assets"]) == {"linux-x64-gpui", "win32-x64-gpui"}
    for key, asset in manifest["assets"].items():
        body = (tmp_path / asset["name"]).read_bytes()
        assert asset["size"] == len(body)
        assert asset["sha256"] == hashlib.sha256(body).hexdigest()
        assert asset["url"] == f"https://github.com/owner/fork/releases/download/fork-{BUILD}/{asset['name']}"
        assert asset["name"].startswith("Hermes-gpui-") and key.endswith("-gpui")


def _break_artifacts(directory, problem):
    windows = directory / f"Hermes-gpui-{BUILD}-win32-x64.zip"
    linux = directory / f"Hermes-gpui-{BUILD}-linux-x64.tar.gz"
    breakers = {
        "missing-native": windows.unlink,
        "missing-native-linux": linux.unlink,
        "empty-native": lambda: windows.write_bytes(b""),
        "wrong-build": lambda: windows.rename(directory / windows.name.replace("1200", "1201")),
        "wrong-commit": lambda: None,
    }
    breakers[problem]()


@pytest.mark.parametrize("problem", ["missing-native", "missing-native-linux", "empty-native", "wrong-build", "wrong-commit"])
def test_incomplete_or_mismatched_artifacts_never_produce_a_feed(tmp_path, problem):
    archives(tmp_path)
    _break_artifacts(tmp_path, problem)
    commit = "b" * 40 if problem == "wrong-commit" else COMMIT
    result = subprocess.run([sys.executable, str(SCRIPT), str(tmp_path), commit, "owner/fork"], capture_output=True, check=False)
    assert result.returncode != 0
    assert not (tmp_path / "latest.json").exists()


def _workflow_env(tmp_path, tools):
    return {
        "HOME": str(tmp_path),
        "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}",
        "GITHUB_REPOSITORY": "strnadchristopher/Pantheon",
        "GITHUB_REF": "refs/heads/main",
        "GITHUB_SHA": COMMIT,
        "GH_TOKEN": "synthetic-test-token",
        "RELEASE_PLAN": "success",
        "RELEASE_GPUI_TESTS": "success",
        "RELEASE_PYTHON": "success",
        "RELEASE_PACKAGES": "success",
    }


@pytest.mark.platforms("linux")
def test_publisher_uploads_the_verified_native_archives_with_the_feed(tmp_path):
    fixtures = tmp_path / "artifacts"
    fixtures.mkdir()
    archives(fixtures)
    (fixtures / "install-gpui.ps1").write_text("# synthetic bootstrap\n", encoding="utf-8")
    (fixtures / "install-gpui.sh").write_text("# synthetic bootstrap\n", encoding="utf-8")
    tools = tmp_path / "bin"
    tools.mkdir()
    gh = tools / "gh"
    gh.write_text('''#!/usr/bin/env python3
import json, os, pathlib, sys
args = sys.argv[1:]
if args[0] == 'api':
    print(os.environ['GITHUB_SHA'] if any('/git/ref/' in arg for arg in args) else '[]')
elif args[:2] == ['release', 'create']:
    pathlib.Path(os.environ['FIXTURE_OUTPUT']).write_text(json.dumps({'args':args, 'manifest':json.loads(pathlib.Path('latest.json').read_text()), 'notes':pathlib.Path(args[args.index('--notes-file')+1]).read_text() if '--notes-file' in args else ''}))
else:
    raise SystemExit('Unexpected gh command: ' + repr(args))
''', encoding="utf-8")
    gh.chmod(0o755)
    output = tmp_path / "published.json"
    env = {**_workflow_env(tmp_path, tools), "FIXTURE_OUTPUT": str(output)}
    subprocess.run(["bash", str(ROOT / "scripts/desktop-fork/publish-release"), COMMIT,
                    "--artifacts", str(fixtures)], env=env, check=True, capture_output=True)
    published = json.loads(output.read_text(encoding="utf-8-sig"))
    assert set(published["manifest"]["assets"]) == {"linux-x64-gpui", "win32-x64-gpui"}
    for asset in published["manifest"]["assets"].values():
        assert asset["name"] in published["args"]
    assert not any(arg.startswith("Hermes-fork-") for arg in published["args"])
    assert "install-gpui.ps1" in published["args"]
    assert "install-gpui.sh" in published["args"]
    assert "install-gpui.sh | bash" in published["notes"]
    assert "Invoke-WebRequest" in published["notes"]


@pytest.mark.platforms("linux")
def test_publisher_refuses_a_release_without_the_linux_installer(tmp_path):
    fixtures = tmp_path / "artifacts"
    fixtures.mkdir()
    archives(fixtures)
    (fixtures / "install-gpui.ps1").write_text("# synthetic bootstrap\n", encoding="utf-8")
    tools = tmp_path / "bin"
    tools.mkdir()
    gh = tools / "gh"
    gh.write_text(
        "#!/usr/bin/env python3\nimport os, sys\n"
        "assert sys.argv[1] == 'api'\n"
        "print(os.environ['GITHUB_SHA'] if any('/git/ref/' in arg for arg in sys.argv) else '[]')\n",
        encoding="utf-8",
    )
    gh.chmod(0o755)
    result = subprocess.run(["bash", str(ROOT / "scripts/desktop-fork/publish-release"), COMMIT,
                             "--artifacts", str(fixtures)], env=_workflow_env(tmp_path, tools),
                            capture_output=True, text=True, check=False)
    assert result.returncode != 0
    assert "missing required native asset install-gpui.sh" in result.stderr
