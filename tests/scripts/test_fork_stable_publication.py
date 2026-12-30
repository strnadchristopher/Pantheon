"""Check the stable release workflow and publisher gates."""
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

from ruamel.yaml import YAML

ROOT = Path(__file__).resolve().parents[2]
PUBLISHER = ROOT / "scripts/desktop-fork/publish-release"
SHA = "abcdef012345" + "0" * 28
BUILD = "20261211.1210-abcdef012345"
GATES = ("RELEASE_PLAN", "RELEASE_PYTHON", "RELEASE_GPUI_TESTS", "RELEASE_PACKAGES")


def test_stable_release_requires_format_preflight_before_tests_and_builds():
    workflow = ROOT / ".github/workflows/fork-release.yml"
    jobs = YAML(typ="safe").load(workflow)["jobs"]
    plan_condition = "needs.plan.outputs.run == 'true'"

    for name in ("tests", "tests-gpui", "gpui"):
        job = jobs[name]
        assert set(job["needs"]) == {"plan", "preflight"}, name
        assert job["if"] == plan_condition, name  # Implicit success() applies to both needs.

    preflight = jobs["preflight"]
    assert preflight["needs"] == "plan"
    assert preflight["if"] == plan_condition
    assert not preflight.get("continue-on-error", False)
    (format_step,) = [step for step in preflight["steps"] if step.get("run") == "cargo fmt --check --all"]
    assert format_step["working-directory"] == "apps/desktop-gpui"
    assert "if" not in format_step
    assert not format_step.get("continue-on-error", False)


@unittest.skipUnless(sys.platform == "linux", "Linux stable publication runner")
class StablePublicationTest(unittest.TestCase):
    def test_only_green_main_can_reach_release_creation(self):
        with tempfile.TemporaryDirectory() as scratch:
            home = Path(scratch)
            fake_gh = home / "gh"
            fake_gh.write_text(
                '#!/usr/bin/env bash\n'
                'case "$*" in\n'
                '  "api repos/"*"git/ref/heads/main"*) echo "$GITHUB_SHA" ;;\n'
                '  "api --paginate "*) echo "[]" ;;\n'
                '  "release create "*) cp latest.json "$FIXTURE_PUBLISHED"; cp notes.md "$FIXTURE_PUBLISHED.notes"; echo "$*" > "$FIXTURE_PUBLISHED.args" ;;\n'
                '  *) exit 91 ;;\n'
                'esac\n',
                encoding="utf-8",
            )
            fake_gh.chmod(0o700)
            artifacts = home / "artifacts"
            artifacts.mkdir()
            for name in (f"Hermes-gpui-{BUILD}-linux-x64.tar.gz",
                         f"Hermes-gpui-{BUILD}-win32-x64.zip"):
                (artifacts / name).write_bytes(b"synthetic release input")
            (artifacts / "install-gpui.sh").write_text(
                'channel=${PANTHEON_CHANNEL:-stable}\n', encoding="utf-8",
            )
            (artifacts / "install-gpui.ps1").write_text(
                "$Channel = else { 'stable' } # default-channel\n", encoding="utf-8",
            )
            published = home / "published.json"
            env = {
                "PATH": os.pathsep.join((str(home), os.defpath)),
                "HOME": str(home), "GH_TOKEN": "unused-by-command-double",
                "GITHUB_REPOSITORY": "strnadchristopher/Pantheon",
                "GITHUB_REF": "refs/heads/main", "GITHUB_SHA": SHA,
                "FIXTURE_PUBLISHED": str(published),
                **dict.fromkeys(GATES, "success"),
            }

            def run(extra_env=None, *args):
                return subprocess.run(
                    [str(PUBLISHER), SHA, "--artifacts", str(artifacts), *args],
                    env={**env, **(extra_env or {})}, capture_output=True, text=True,
                    encoding="utf-8", timeout=15, check=False,
                )

            for gate in GATES:
                for status in ("failure", "cancelled", "skipped", ""):
                    with self.subTest(gate=gate, status=status):
                        result = run({gate: status})
                        self.assertNotEqual(result.returncode, 0, result.stdout)
                        self.assertFalse(published.exists())
            self.assertNotEqual(run({"GITHUB_REF": "refs/heads/beta"}).returncode, 0)
            self.assertNotEqual(run(None, "--channel", "beta").returncode, 0)
            self.assertFalse(published.exists())
            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            manifest = json.loads(published.read_text(encoding="utf-8"))
            self.assertEqual(manifest["commit"], SHA)
            self.assertEqual(manifest["channel"], "stable")
            self.assertCountEqual(manifest["assets"], ("linux-x64-gpui", "win32-x64-gpui"))
            cargo = tomllib.loads((ROOT / "apps/desktop-gpui/Cargo.toml").read_text(encoding="utf-8"))
            version = cargo["package"]["version"]
            args = Path(f"{published}.args").read_text(encoding="utf-8")
            self.assertIn(f"release create fork-{BUILD} ", args)
            self.assertIn(f"--title Pantheon {version} ", args)
            notes = Path(f"{published}.notes").read_text(encoding="utf-8")
            self.assertIn(f"Pantheon {version} stable, build {BUILD}, commit {SHA}.", notes)


if __name__ == "__main__":
    unittest.main()
