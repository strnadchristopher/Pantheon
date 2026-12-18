"""Run the real beta publisher with a local GitHub command double."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PUBLISHER = ROOT / "scripts/desktop-fork/publish-beta"
SHA = "abcdef012345" + "0" * 28
BUILD = "20261216.1210-abcdef012345"
OLD = ("20261216.0900-111111111111", "20261216.1000-222222222222", "20261216.1100-333333333333")
# Beta publishes on its packages alone; the GPUI test result reports there and gates main.
GATES = ("RELEASE_PACKAGES",)


@unittest.skipUnless(sys.platform == "linux", "Linux beta publication runner")
class BetaPublicationTest(unittest.TestCase):
    def test_green_beta_rolls_the_channel_beta_feed(self):
        with tempfile.TemporaryDirectory() as scratch:
            home = Path(scratch)
            calls = home / "calls"
            published = home / "published"
            published.mkdir()
            assets = "\n".join(f"Hermes-gpui-{b}-{s}" for b in OLD
                               for s in ("linux-x64.tar.gz", "win32-x64.zip"))
            fake_gh = home / "gh"
            fake_gh.write_text(
                '#!/usr/bin/env bash\n'
                'echo "$*" >> "$FIXTURE_CALLS"\n'
                'case "$*" in\n'
                '  "api repos/"*"git/ref/heads/beta"*) echo "${FIXTURE_HEAD:-$GITHUB_SHA}" ;;\n'
                '  "release view channel-beta -R "*"--json assets"*) printf "%s\\n" "$FIXTURE_ASSETS" ;;\n'
                '  "release view channel-beta -R "*) exit 0 ;;\n'
                '  "release upload "*) for f in "$@"; do [ -f "$f" ] && cp "$f" "$FIXTURE_PUBLISHED/"; done ;;\n'
                '  "release edit "*|"release delete-asset "*) ;;\n'
                '  *) exit 91 ;;\n'
                'esac\n',
                encoding="utf-8",
            )
            fake_gh.chmod(0o700)
            artifacts = home / "artifacts"
            artifacts.mkdir()
            for name in (f"Hermes-gpui-{BUILD}-linux-x64.tar.gz", f"Hermes-gpui-{BUILD}-win32-x64.zip"):
                (artifacts / name).write_bytes(b"synthetic release input")
            for name in ("install-gpui.sh", "install-gpui.ps1"):
                (artifacts / name).write_bytes((ROOT / "apps/desktop-gpui/packaging" / name).read_bytes())
            env = {
                "PATH": os.pathsep.join((str(home), os.defpath)),
                "HOME": str(home), "GH_TOKEN": "unused-by-command-double",
                "GITHUB_REPOSITORY": "strnadchristopher/Pantheon",
                "GITHUB_REF": "refs/heads/beta", "GITHUB_SHA": SHA,
                "FIXTURE_PUBLISHED": str(published), "FIXTURE_CALLS": str(calls),
                "FIXTURE_ASSETS": assets + f"\nHermes-gpui-{BUILD}-linux-x64.tar.gz\nlatest.json",
                **dict.fromkeys(GATES, "success"),
            }

            def run(extra_env=None):
                return subprocess.run(
                    [str(PUBLISHER), SHA, "--artifacts", str(artifacts)],
                    env={**env, **(extra_env or {})}, capture_output=True, text=True,
                    encoding="utf-8", timeout=15, check=False,
                )

            for gate in GATES:
                for status in ("failure", "cancelled", "skipped", ""):
                    with self.subTest(gate=gate, status=status):
                        self.assertNotEqual(run({gate: status}).returncode, 0)
            self.assertNotEqual(run({"GITHUB_REF": "refs/heads/main"}).returncode, 0)
            # A red GPUI test job reports on beta; it does not hold the publish.
            red_tests = run({"RELEASE_GPUI_TESTS": "failure", "FIXTURE_HEAD": "f" * 40})
            self.assertEqual(red_tests.returncode, 0, red_tests.stderr)
            self.assertIn("moved on", red_tests.stdout)
            # A newer push owns the feed: an older build never overwrites it.
            moved = run({"FIXTURE_HEAD": "f" * 40})
            self.assertEqual(moved.returncode, 0, moved.stderr)
            self.assertIn("moved on", moved.stdout)
            self.assertEqual(list(published.iterdir()), [])

            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            manifest = json.loads((published / "latest.json").read_text(encoding="utf-8"))
            self.assertEqual((manifest["commit"], manifest["channel"], manifest["buildId"]), (SHA, "beta", BUILD))
            self.assertEqual(
                manifest["assets"]["win32-x64-gpui"]["url"],
                f"https://github.com/strnadchristopher/Pantheon/releases/download/channel-beta/"
                f"Hermes-gpui-{BUILD}-win32-x64.zip",
            )
            # The published installers default to beta.
            self.assertIn("'beta' } # default-channel", (published / "install-gpui.ps1").read_text(encoding="utf-8"))
            self.assertIn(":-beta} # default-channel", (published / "install-gpui.sh").read_text(encoding="utf-8"))
            log = calls.read_text(encoding="utf-8").splitlines()
            uploads = [line for line in log if line.startswith("release upload")]
            self.assertTrue(uploads[-1].endswith("latest.json"), "the feed is uploaded after its archives")
            # Keep the newest three builds: the new one and the two newest old ones.
            deleted = [line for line in log if line.startswith("release delete-asset")]
            self.assertEqual(len(deleted), 2)
            self.assertTrue(all(OLD[0] in line for line in deleted))


if __name__ == "__main__":
    unittest.main()
