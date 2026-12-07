"""Headless tests of focused draft dispatch and its observation requirements."""
import io
from contextlib import redirect_stderr
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from parity_driver import (
    DRAFT_SCENES,
    draft_checkpoint,
    draft_lifecycle,
    draft_observed,
    main,
    parse_args,
    run_scenarios,
    streaming,
    tray,
)


class DraftSceneSelectionTest(unittest.TestCase):
    def runner(self, *flags):
        args = parse_args([*flags, "/fixture-binary"])
        contract = {"scenes": {scene: None for scene in (*DRAFT_SCENES, "empty", "tray-restored")}}
        return SimpleNamespace(scene=args.scene, intro_only=args.intro_only, contract=contract, run=Mock())

    def test_focused_selection_launches_only_the_draft_journey(self):
        for scene in DRAFT_SCENES:
            with self.subTest(scene=scene):
                runner = self.runner("--scene", scene)
                self.assertEqual(run_scenarios(runner), {scene})
                runner.run.assert_called_once_with(draft_lifecycle)

    def test_full_and_intro_keep_the_full_contract_gate(self):
        full = self.runner()
        self.assertEqual(run_scenarios(full), set(full.contract["scenes"]))
        self.assertEqual(full.run.call_args_list[0].args, (streaming,))
        self.assertIn((draft_lifecycle,), [call.args for call in full.run.call_args_list])
        self.assertEqual(full.run.call_args_list[-1].args, (tray,))
        intro = self.runner("--intro-only")
        self.assertEqual(run_scenarios(intro), set(intro.contract["scenes"]))
        intro.run.assert_called_once_with(streaming)

    def test_incompatible_or_out_of_scope_selections_fail(self):
        for args in (("--scene", "palette"), ("--intro-only", "--scene", "draft-refocused")):
            with self.subTest(args=args), redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                self.runner(*args)

    def test_exit_gate_accepts_only_a_complete_run_for_the_selected_mode(self):
        for flags, recorded, status in (
            (("--scene", "draft-refocused"), {"draft-refocused"}, 0),
            (("--scene", "draft-refocused"), {"draft-blurred"}, 2),
            ((), {"draft-refocused"}, 2),
            (("--intro-only",), {"empty"}, 2),
        ):
            with self.subTest(flags=flags, recorded=recorded):
                runner = self.runner(*flags)
                runner.recorded, runner.errors, runner.x11 = recorded, [], Mock()
                with patch("parity_driver.parse_args"), patch("parity_driver.Runner", return_value=runner):
                    with redirect_stderr(io.StringIO()):
                        self.assertEqual(main(), status)
                runner.x11.close.assert_called_once()

    def test_only_requested_checkpoint_captures_and_stops(self):
        for target in (*DRAFT_SCENES, None):
            with self.subTest(target=target):
                window = SimpleNamespace(runner=SimpleNamespace(scene=target), capture=Mock())
                ready = object()
                visited = []
                for scene in DRAFT_SCENES:
                    visited.append(scene)
                    if draft_checkpoint(window, scene, {}, ready):
                        break
                self.assertEqual(visited[-1], target or DRAFT_SCENES[-1])
                self.assertEqual([call.args[0] for call in window.capture.call_args_list],
                                 list(DRAFT_SCENES) if target is None else [target])
                self.assertTrue(all(call.kwargs["ready"] is ready for call in window.capture.call_args_list))


class DraftObservationTest(unittest.TestCase):
    def test_requires_painted_text_and_a_collapsed_utf8_caret(self):
        draft = "café\nline"
        end = len(draft.encode("utf-8"))
        frame = {
            "state": {"draft": draft, "windowActive": True, "dark": True, "portal": True, "overlay": None,
                      "compact": False, "draftSelectionBytes": [end, end]},
            "anchors": {"composer": {}, "draft": {"text": {"value": draft},
                        "ax": {"role": "textbox", "focused": True}}},
        }
        self.assertTrue(draft_observed(frame, draft, True, at_end=True))
        frame["state"]["draftSelectionBytes"] = [0, end]
        self.assertFalse(draft_observed(frame, draft, True, at_end=True))
        frame["anchors"]["draft"]["ax"]["focused"] = False
        self.assertTrue(draft_observed(frame, draft, False))
        frame["state"]["windowActive"] = False
        self.assertFalse(draft_observed(frame, draft, False))
        frame["state"]["windowActive"] = True
        frame["state"]["dark"] = False
        self.assertFalse(draft_observed(frame, draft, False))
        frame["state"]["dark"] = True
        frame["anchors"]["draft"]["text"]["value"] = "different"
        self.assertFalse(draft_observed(frame, draft, False))


if __name__ == "__main__":
    unittest.main()
