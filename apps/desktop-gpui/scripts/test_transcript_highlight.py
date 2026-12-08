"""Exercise an explicitly prepared Shiki worker with local fixtures."""
import json
from pathlib import Path
import subprocess
import sys
import unittest


class TranscriptHighlightTest(unittest.TestCase):
    worker = None

    def test_prepared_worker_preserves_text_and_applies_fork_policy(self):
        if self.worker is None:
            self.skipTest("pass a prepared transcript-highlight.mjs to run this integration test")
        requests = [
            {"language": "sh", "code": "echo 'café'\n# comment", "dark": True},
            {"language": "bash", "code": "# comment", "dark": False},
            {"language": "unknown-grammar", "code": "const value = 1", "dark": True},
            {"language": "", "code": "Write a few words on this line.\n"
             "Continue the whole sentence here.\nEnd the thought with this line.", "dark": True},
        ]
        result = subprocess.run(
            ["node", "--", str(self.worker)], env={}, encoding="utf-8",
            input="".join(json.dumps(request) + "\n" for request in requests),
            capture_output=True, check=True, timeout=10,
        )
        dark, light, unknown, prose = map(json.loads, result.stdout.splitlines())
        self.assertEqual(dark, {"kind": "tokens", "lines": [
            [["echo", "#6CB6FF"], [" ", "#ADBAC7"], ["'café'", "#96D0FF"]],
            [["# comment", "#768390"]],
        ]})
        self.assertEqual(light, {"kind": "tokens", "lines": [[["# comment", "#57606a"]]]})
        self.assertEqual(unknown, {"kind": "plain"})
        self.assertEqual(prose, {"kind": "prose"})


if __name__ == "__main__":
    TranscriptHighlightTest.worker = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
