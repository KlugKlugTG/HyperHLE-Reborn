"""Exercise the summary CLI against synthetic matrix artifacts."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


DIRECTORY = Path(__file__).resolve().parent
REPOSITORY = DIRECTORY.parents[1]


class SummarySelectionTests(unittest.TestCase):
    def setUp(self):
        workspace = self.enterContext(TemporaryDirectory())
        self.collected = Path(workspace) / "collected"
        self.report = Path(workspace) / "report"
        manifest = json.loads((DIRECTORY / "games.json").read_text())
        self.selected, self.unselected = manifest[:2]

    def write_artifact(self, game):
        folder = self.collected / f"compatibility-game-{game['id']}"
        folder.mkdir(parents=True)
        (folder / "result.json").write_text(json.dumps({"status": "skipped", "reason": "Synthetic"}))

    def run_summary(self, selection):
        return subprocess.run(
            [sys.executable, str(DIRECTORY / "summarize.py"), str(self.collected), str(self.report)],
            env=dict(os.environ, SELECTED_FIXTURE_IDS=json.dumps(selection)),
            cwd=REPOSITORY,
            capture_output=True,
            check=False,
            text=True,
        )

    def test_subset_summary_does_not_require_unselected_results(self):
        self.write_artifact(self.selected)
        result = self.run_summary([self.selected["id"]])
        self.assertEqual(result.returncode, 0, result.stderr)
        reviewed = json.loads((self.report / "results.json").read_text())
        self.assertEqual(list(reviewed), [self.selected["id"]])
        self.assertNotIn(self.unselected["name"], result.stdout)
        self.assertNotIn("No matrix result", result.stdout)

    def test_missing_selected_result_fails_even_with_unselected_artifact(self):
        self.write_artifact(self.unselected)
        result = self.run_summary([self.selected["id"]])
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(f"| {self.selected['name']} | No matrix result |", result.stdout)
        self.assertNotIn(self.unselected["name"], result.stdout)
        self.assertEqual(json.loads((self.report / "results.json").read_text()), {})

    def test_invalid_summary_selection_fails_closed(self):
        for selection in (None, [], [self.selected["id"]] * 2, ["missing-summary-fixture"]):
            with self.subTest(selection=selection):
                result = self.run_summary(selection)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("expected a nonempty JSON array of unique known fixture IDs", result.stderr)
                self.assertFalse(self.report.exists())
