"""Synthetic probe regression tests. No game, window system or emulator needed."""

from contextlib import chdir, redirect_stdout
import importlib.util
import io
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch, Mock

from PIL import Image

HERE = Path(__file__).resolve().parent


def load_script(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


tap = load_script("tap", HERE.parent / "ai-tap-sequence.py")
runner = load_script("runner", HERE / "run-game.py")
summary = load_script("summary", HERE / "summarize.py")


class ProbeEvidenceTest(unittest.TestCase):
    def no_window(self, code):
        proc = Mock(pid=112, stdout=[])
        proc.poll.return_value = code
        # If cleanup killed the emulator, the OS status after wait is -9.
        proc.wait.return_value = -9 if code is None else code
        with TemporaryDirectory() as tmp:
            out = Path(tmp)
            argv = ["tap", __file__, "--exe", sys.executable, "--out", tmp, "--cwd", tmp]
            with (patch.object(sys, "argv", argv),
                  patch.object(tap.subprocess, "Popen", return_value=proc),
                  patch.object(tap, "find_window", return_value=None),
                  patch.object(tap.time, "sleep"),
                  redirect_stdout(io.StringIO())):
                self.assertEqual(tap.main(), 1)
            metrics = json.loads((out / "metrics.json").read_text())
        return proc, metrics

    def test_window_timeout_is_not_emulator_exit(self):
        proc, metrics = self.no_window(None)
        proc.kill.assert_called_once_with()
        self.assertFalse(metrics["window_found"])
        self.assertIsNone(metrics["emulator_exit_before_cleanup"])
        self.assertEqual(summary.visual_outcome({"tap_exit": 1, "metrics": metrics}, set()),
                         "No window; probe stopped emulator")

    def test_early_exit_including_zero_is_not_cleanup(self):
        for code in (0, -11):
            with self.subTest(code=code):
                proc, metrics = self.no_window(code)
                proc.kill.assert_not_called()
                self.assertEqual(metrics["emulator_exit_before_cleanup"], code)
                self.assertEqual(summary.visual_outcome({"tap_exit": 1, "metrics": metrics}, set()),
                                 f"Emulator exited ({code})")

    def test_exit_evidence_and_probe_status_are_separate(self):
        for result, flags, expected in [
            ({"tap_exit": 1, "guest_exit": -9}, set(), "Legacy exit code -9 (origin unknown)"),
            ({"tap_exit": 124}, set(), "Probe time limit"),
            ({"tap_exit": 1}, set(), "Probe failed (1)"),
            ({"tap_exit": 0}, set(), "Probe completed"),
            ({"tap_exit": 0}, {"exit"}, "Guest exit call logged"),
            ({"tap_exit": 1}, {"exit", "fatal"}, "Fatal logged"),
        ]:
            with self.subTest(result=result, flags=flags):
                self.assertEqual(summary.visual_outcome(result, flags), expected)

    def test_matrix_entry_point_does_not_treat_liveness_as_gameplay(self):
        with TemporaryDirectory() as tmp, chdir(tmp):
            root = Path(tmp)
            (root / "emulator").mkdir()
            compat = root / "dev-scripts/compatibility"
            compat.mkdir(parents=True)
            game = {"id": "fixture", "name": "Fixture"}
            (compat / "games.json").write_text(json.dumps([game]))
            out = root / "collected" / game["id"]
            shots = out / "shots"
            shots.mkdir(parents=True)
            (out / "tap.log").write_text("FAIL: emulator window never appeared (exit code -9)\n")
            (shots / "metrics.json").write_text(json.dumps(
                {"window_found": True, "emulator_exit_before_cleanup": None}))
            Image.new("RGB", (16, 16), "black").save(shots / "final.png")
            frames = [{"name": "final.png", "screen": "black"}]
            result = {"id": game["id"]}
            with (patch.object(runner, "ROOT", root), patch.object(runner, "run_logged", return_value=124),
                  patch.object(runner, "capture_audio", return_value=(0, {"status": "quiet"})),
                  patch.object(runner, "describe_frames", return_value=frames)):
                runner.observe(game, root / "not-a-real-ipa", out, root, result)
            self.assertNotIn("guest_exit", result)  # no parsing emulator/driver text for host status
            self.assertEqual(result["gameplay"], "not assessed")
            (out / "result.json").write_text(json.dumps(result))
            with redirect_stdout(io.StringIO()):
                self.assertEqual(summary.summarize(root / "collected", root / "report"), 0)
            md = (root / "report" / "results.md").read_text()
            self.assertIn("| Review | Review | Probe completed | — | black |", md)
            payload = json.loads((root / "report" / "results.json").read_text())["fixture"]
            self.assertEqual(payload["gameplay"], "not assessed")


if __name__ == "__main__":
    unittest.main()
