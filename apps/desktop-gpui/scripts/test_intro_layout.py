"""Headless checks for the intro driver's paint-geometry preconditions."""
import unittest

from parity_driver import intro_layout, overlay_closed_at


class IntroLayoutTest(unittest.TestCase):
    def setUp(self):
        self.frame = {
            "viewport": [1200, 800],
            "anchors": {
                "rail": {"rect": [0, 0, 5120, 51200]},
                "sidebar": {"rect": [5184, 448, 26944, 48576]},
                "welcome": {"rect": [26944, 3520, 76352, 48576]},
            },
        }

    def test_full_height_rail_and_joined_panels(self):
        self.assertTrue(intro_layout(self.frame, "welcome"))
        self.assertFalse(intro_layout(self.frame, "chat"))

    def test_content_height_rail_fails(self):
        self.frame["anchors"]["rail"]["rect"][1] = 9600
        self.frame["anchors"]["rail"]["rect"][3] = 41600
        self.assertFalse(intro_layout(self.frame, "welcome"))

    def test_sash_gutter_fails(self):
        self.frame["anchors"]["welcome"]["rect"][0] += 256
        self.assertFalse(intro_layout(self.frame, "welcome"))


class IntroFocusTest(unittest.TestCase):
    def setUp(self):
        self.frame = {
            "state": {"overlay": None, "overlayFocused": False},
            "anchors": {"draft": {"ax": {"role": "textbox", "focused": True}}},
        }

    def test_uncovered_editor_requires_real_focus(self):
        self.assertTrue(overlay_closed_at(self.frame, "draft", "textbox"))
        self.frame["anchors"]["draft"]["ax"]["focused"] = False
        self.assertFalse(overlay_closed_at(self.frame, "draft", "textbox"))

    def test_still_open_tray_blocks_typing_even_with_editor_focus(self):
        self.frame["state"]["overlay"] = "tray"
        self.assertFalse(overlay_closed_at(self.frame, "draft", "textbox"))

    def test_lingering_dialog_blocks_typing_even_if_model_says_closed(self):
        self.frame["anchors"]["dialog"] = {"ax": None}
        self.assertFalse(overlay_closed_at(self.frame, "draft", "textbox"))


if __name__ == "__main__":
    unittest.main()
