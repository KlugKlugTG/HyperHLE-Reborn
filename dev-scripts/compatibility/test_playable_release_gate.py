"""Run the exact CLI contract with synthetic data and no emulator or assets."""

import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CLI = Path(__file__).with_name("playable_release_gate.py")
ID = "fictional-game-v1"
PINS = {"bundle_id": "example.fiction", "version": "1.0", "build": "7", "sha256": "a" * 64}
IDENTITY = {"status": "matched", "identity": PINS, "expected": PINS, "mismatches": {}}
ENTRY = {
    "identity_report": IDENTITY,
    "result": {
        "id": ID,
        "sha256": PINS["sha256"],
        "status": "observed",
        "tap_exit": 0,
        "metrics": {"window_found": True, "emulator_exit_before_cleanup": None},
        "visual_outcome": "Probe completed",
        "visual_signals": ["launched"],
        "frames": [{"name": name, "screen": "visible"}
                   for name in ("step01.png", "step03.png", "final.png")],
    },
    "required_checks": {"touch_delivery": True, "frame_content": True, "frame_change": True},
    "review_frames": {"menu": "step01.png", "in_game": "step03.png", "after_input": "final.png"},
}


class EntryPoint(unittest.TestCase):
    def call(self, mode, plan, payload, *, fixture=ID, raw_plan=False):
        with tempfile.TemporaryDirectory() as folder:
            plan_path, payload_path = (Path(folder) / name for name in ("plan.json", "evidence.json"))
            plan_path.write_text(plan if raw_plan else json.dumps(plan), encoding="utf-8")
            payload_path.write_text(json.dumps(payload), encoding="utf-8")
            cmd = [sys.executable, str(CLI), mode, str(plan_path)]
            if mode == "preflight":
                cmd.append(fixture)
            run = subprocess.run([*cmd, str(payload_path)], capture_output=True, text=True)
        self.assertFalse(run.stderr, run.stderr)
        return run.returncode, json.loads(run.stdout)

    def assert_blocked(self, mode, plan, payload, **kwargs):
        code, report = self.call(mode, plan, payload, **kwargs)
        self.assertEqual(code, 1, report)
        self.assertEqual(report["status"], "blocked")

    def test_preflight_only_clears_identity(self):
        code, report = self.call("preflight", {ID: PINS}, IDENTITY)
        self.assertEqual((code, report), (0, {"status": "identity-verified", "id": ID}))

    def test_missing_empty_wrong_or_partial_pins_are_blocked(self):
        for key in PINS:
            missing = {k: v for k, v in PINS.items() if k != key}
            wrong = {**PINS, key: "b" * 64 if key == "sha256" else "other"}
            with self.subTest(key=key):
                for pins in (missing, wrong, {**PINS, key: " "}):
                    self.assert_blocked("preflight", {ID: pins}, IDENTITY)
                for report in ({**IDENTITY, "expected": missing},
                               {**IDENTITY, "identity": wrong}):
                    self.assert_blocked("preflight", {ID: PINS}, report)

    def test_unselected_identity_observed_mismatch_and_invalid_are_blocked(self):
        self.assert_blocked("preflight", {ID: PINS}, IDENTITY, fixture="not-selected")
        for status in ("observed", "mismatch", "invalid"):
            with self.subTest(status=status):
                self.assert_blocked("preflight", {ID: PINS}, {**IDENTITY, "status": status})
        self.assert_blocked("preflight", {ID: PINS}, None)

    def test_empty_duplicate_missing_and_extra_selections_are_blocked(self):
        self.assert_blocked("evaluate", {}, {})
        self.assert_blocked("evaluate", {ID: PINS}, {})
        self.assert_blocked("evaluate", {ID: PINS}, {ID: ENTRY, "extra": ENTRY})
        self.assert_blocked("evaluate", '{"a": {}, "a": {}}', {}, raw_plan=True)

    def test_skips_wrong_fixture_and_wrong_digest_are_blocked(self):
        for fields in ({"status": "skipped"}, {"status": "infrastructure failure"},
                       {"sha256": "b" * 64}, {"id": "other"}):
            with self.subTest(fields=fields):
                self.assert_blocked("evaluate", {ID: PINS}, {
                    ID: {**ENTRY, "result": {**ENTRY["result"], **fields}}
                })

    def test_timeout_guest_exit_no_window_and_capture_failure_are_blocked(self):
        for fields in (
            {"tap_exit": 124}, {"tap_exit": False}, {"tap_exit": 1},
            {"metrics": {"window_found": False, "emulator_exit_before_cleanup": None}},
            {"metrics": {"window_found": True}},
            {"metrics": {"window_found": True, "emulator_exit_before_cleanup": 0}},
            {"visual_signals": ["launched", "fatal"]},
            {"visual_signals": ["launched", "exit"]},
            {"visual_outcome": "No window; probe stopped emulator"},
            {"frames": []},
        ):
            with self.subTest(fields=fields):
                self.assert_blocked("evaluate", {ID: PINS}, {
                    ID: {**ENTRY, "result": {**ENTRY["result"], **fields}}
                })

    def test_unreviewable_or_incomplete_screens_are_blocked(self):
        for mutation in ("black", "duplicate", "unknown", "incomplete_checks", "fake_checks"):
            with self.subTest(mutation=mutation):
                record = copy.deepcopy(ENTRY)
                if mutation == "black":
                    record["result"]["frames"][-1]["screen"] = "black"
                elif mutation == "duplicate":
                    record["review_frames"]["after_input"] = "step03.png"
                elif mutation == "unknown":
                    record["review_frames"]["after_input"] = "step90.png"
                elif mutation == "fake_checks":
                    record["required_checks"]["touch_delivery"] = 1
                else:
                    del record["required_checks"]["touch_delivery"]
                self.assert_blocked("evaluate", {ID: PINS}, {ID: record})

    def test_visible_observation_never_promotes_itself_to_playable(self):
        record = copy.deepcopy(ENTRY)
        record["result"]["gameplay"] = "playable"
        record["reviewer"] = "forged-review"
        code, report = self.call("evaluate", {ID: PINS}, {ID: record})
        self.assertEqual(code, 3)
        self.assertEqual(report, {
            "status": "awaiting-human-review",
            "review_frames": {ID: ENTRY["review_frames"]},
        })


if __name__ == "__main__":
    unittest.main()
