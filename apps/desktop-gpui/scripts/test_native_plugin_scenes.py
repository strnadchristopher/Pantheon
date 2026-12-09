"""The existing native producer must accept every previously blocked scene."""
import unittest
from parity_driver import parse_args


class NativePluginScenes(unittest.TestCase):
    def test_plugin_scenes_have_a_native_producer_entry_point(self):
        for scene in ("plugin-block", "plugin-page", "plugin-workspace"):
            with self.subTest(scene=scene):
                args = parse_args(["--scene", scene, "/synthetic/not-launched"])
                self.assertEqual(args.scene, scene)


if __name__ == "__main__":
    unittest.main()
