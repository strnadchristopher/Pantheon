#!/usr/bin/env python3
"""Exercise real PNG decoding, bundle validation and comparison via small fixtures."""
import copy
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from parity import CONTRACT, compare, validate_bundle, write_png


class ParityTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent)
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.reference = self.root / "reference"
        self.candidate = self.root / "candidate"
        self.report = self.root / "report"
        self.contract = {
            "schema": 1, "base": CONTRACT["base"], "viewports": {"tiny": [3, 2]},
            "scenes": {
                "first": ["tiny", ["close", "reply"], ["present"]],
                "second": ["tiny", ["close", "reply"], ["present"]],
            },
            "distinct": [["first", "second"]],
        }
        self.frame = {
            "viewport": [3, 2],
            "anchors": {
                "close": {
                    "rect": [0, 0, 64, 64],
                    "ax": {"role": "button", "name": "Close", "focused": True, "disabled": False},
                    "text": None,
                },
                "reply": {
                    "rect": [64, 0, 192, 128], "ax": None,
                    "text": {"value": "Mock", "fonts": ["Mock Sans"], "size": 64, "lineRects": [[64, 0, 192, 64]]},
                },
            },
            "checks": {"present": True},
        }
        manifest = {
            "schema": 1, "base": CONTRACT["base"], "producer": "electron",
            "environment": {
                "os": "linux", "arch": "x64", "display": "x11", "locale": "en-US", "timezone": "UTC",
                "scale": 1, "motion": "reduce", "fontsSha256": "0" * 64,
            },
        }
        self.images = {
            "first": bytes([8, 16, 32, 255, 0, 0, 0, 255]) * 3,
            "second": bytes([9, 16, 32, 255, 0, 0, 0, 255]) * 3,
        }
        for bundle, producer in ((self.reference, "electron"), (self.candidate, "native")):
            bundle.mkdir()
            manifest["producer"] = producer
            self.write(bundle / "run.json", manifest)
            for name, pixels in self.images.items():
                self.write(bundle / f"{name}.json", self.frame)
                write_png(bundle / f"{name}.png", pixels, 3, 2)

    @staticmethod
    def write(path, data):
        path.write_text(json.dumps(data), encoding="utf-8")

    def compare(self):
        return compare(self.reference, self.candidate, self.report, self.contract)

    def test_match(self):
        self.assertEqual(self.compare(), {})
        self.assertEqual(json.loads((self.report / "comparison.json").read_text(encoding="utf-8-sig")), {})

    def test_reference_repeat_compares_two_electron_runs_with_bom(self):
        manifest = self.candidate / "run.json"
        data = json.loads(manifest.read_text(encoding="utf-8-sig"))
        data["producer"] = "electron"
        manifest.write_text(json.dumps(data), encoding="utf-8-sig")  # windows-footgun: ok — fixture reproduces a BOM-prefixed run manifest
        self.assertEqual(compare(self.reference, self.candidate, self.report, self.contract, "electron"), {})

    def test_one_channel_change_creates_exact_crop_and_full_diff(self):
        image = bytearray(self.images["first"])
        image[0] += 1
        write_png(self.candidate / "first.png", image, 3, 2)
        mismatch = self.compare()["first"]
        self.assertEqual(mismatch["changedPixels"], 1)
        self.assertEqual(mismatch["anchors"]["close"]["changedPixels"], 1)
        self.assertTrue((self.report / "first.diff.png").is_file())
        self.assertTrue((self.report / "first.close.candidate.png").is_file())

    def test_geometry_shift_fails_even_when_pixels_match(self):
        shifted = copy.deepcopy(self.frame)
        shifted["anchors"]["close"]["rect"] = [1, 0, 65, 64]
        self.write(self.candidate / "first.json", shifted)
        mismatch = self.compare()["first"]
        self.assertEqual(mismatch["changedPixels"], 0)
        self.assertIn("close", mismatch["anchors"])

    def test_font_wrapping_and_accessibility_changes_fail(self):
        changed = copy.deepcopy(self.frame)
        changed["anchors"]["close"]["ax"]["focused"] = False
        changed["anchors"]["reply"]["text"]["fonts"] = ["Fallback"]
        changed["anchors"]["reply"]["text"]["lineRects"] = [[64, 64, 192, 128]]
        self.write(self.candidate / "first.json", changed)
        self.assertEqual(set(self.compare()["first"]["anchors"]), {"close", "reply"})

    def test_missing_frame_rejected(self):
        (self.candidate / "second.png").unlink()
        with self.assertRaisesRegex(ValueError, "bundle files differ"):
            self.compare()

    def test_missing_anchor_rejected(self):
        changed = copy.deepcopy(self.frame)
        del changed["anchors"]["reply"]
        self.write(self.candidate / "first.json", changed)
        with self.assertRaisesRegex(ValueError, "missing or extra anchor"):
            self.compare()

    def test_wrong_png_geometry_rejected(self):
        write_png(self.candidate / "first.png", self.images["first"], 2, 3)
        with self.assertRaisesRegex(ValueError, "PNG dimensions differ"):
            self.compare()

    def test_flat_frames_rejected(self):
        write_png(self.candidate / "first.png", bytes([0, 0, 0, 255]) * 6, 3, 2)
        with self.assertRaisesRegex(ValueError, "flat or invisible frame"):
            self.compare()

    def test_reused_frame_rejected(self):
        write_png(self.candidate / "first.png", self.images["second"], 3, 2)
        with self.assertRaisesRegex(ValueError, "identical images"):
            self.compare()

    def test_interaction_must_be_true(self):
        for evidence in (False, 1):
            changed = copy.deepcopy(self.frame)
            changed["checks"]["present"] = evidence
            self.write(self.candidate / "first.json", changed)
            with self.assertRaisesRegex(ValueError, "interaction check"):
                validate_bundle(self.candidate, "native", self.contract)

    def test_different_font_environment_rejected(self):
        run = self.candidate / "run.json"
        manifest = json.loads(run.read_text(encoding="utf-8-sig"))
        manifest["environment"]["fontsSha256"] = "1" * 64
        self.write(run, manifest)
        with self.assertRaisesRegex(ValueError, "capture environments differ"):
            self.compare()

    def test_focused_capture_uses_same_diff_for_pixels_and_geometry(self):
        for bundle in (self.reference, self.candidate):
            manifest = json.loads((bundle / "run.json").read_text(encoding="utf-8-sig"))
            self.write(bundle / "run.json", dict(manifest, producer="electron", scene="first"))
            (bundle / "second.png").unlink()
            (bundle / "second.json").unlink()
        image = bytearray(self.images["first"])
        image[0] += 1
        write_png(self.candidate / "first.png", image, 3, 2)
        frame = copy.deepcopy(self.frame)
        frame["anchors"]["close"]["rect"] = [1, 0, 65, 64]
        self.write(self.candidate / "first.json", frame)
        findings = compare(self.reference, self.candidate, self.report, self.contract, "electron", scene="first")
        self.assertEqual(findings["first"]["changedPixels"], 1)
        self.assertEqual(findings["first"]["anchors"]["close"]["candidate"]["rect"], [1, 0, 65, 64])

    def test_focus_rejects_extra_frame_and_wrong_scene(self):
        manifest = json.loads((self.reference / "run.json").read_text(encoding="utf-8-sig"))
        self.write(self.reference / "run.json", dict(manifest, scene="first"))
        with self.assertRaisesRegex(ValueError, "expected focused capture of second"):
            validate_bundle(self.reference, "electron", self.contract, scene="second")
        with self.assertRaisesRegex(ValueError, "bundle files differ"):
            validate_bundle(self.reference, "electron", self.contract, scene="first")

    def test_focused_cli_pair_cannot_pass_any_full_command(self):
        for bundle in (self.reference, self.candidate):
            (bundle / "first.png").unlink()
            (bundle / "first.json").unlink()
            (bundle / "second.png").unlink()
            (bundle / "second.json").unlink()
            manifest = json.loads((bundle / "run.json").read_text(encoding="utf-8-sig"))
            self.write(bundle / "run.json", dict(manifest, producer="electron", scene="welcome"))
            width, height = CONTRACT["viewports"][CONTRACT["scenes"]["welcome"][0]]
            self.write(bundle / "welcome.json", {
                "viewport": [width, height], "checks": {"welcomeVisible": True},
                "anchors": {"welcome": {"rect": [0, 0, 64, 64], "text": None, "ax": None}},
            })
            pixels = bytes([1, 0, 0, 255]) + bytes([0, 0, 0, 255]) * (width * height - 1)
            write_png(bundle / "welcome.png", pixels, width, height)

        def cli(*args):
            return subprocess.run(
                [sys.executable, "-B", str(Path(__file__).with_name("parity.py")), *map(str, args)],
                capture_output=True, text=True, encoding="utf-8", check=False,
            )

        for command in ("validate", "compare", "reproduce"):
            args = [self.reference] if command == "validate" else [self.reference, self.candidate, self.report]
            result = cli(command, *args)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn("focused capture cannot satisfy the full parity gate", result.stderr)
        result = cli("reproduce-scene", "welcome", self.reference, self.candidate, self.report)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("0 mismatched frames of 1 for welcome", result.stdout)


if __name__ == "__main__":
    unittest.main()
