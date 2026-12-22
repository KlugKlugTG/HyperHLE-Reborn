import json
import os
import subprocess
import sys
import unittest

from select_fixtures import MANIFEST_PATH, select_fixtures


MANIFEST = [{"id": "game-two"}, {"id": "game-one"}, {"id": "game-three"}]


class FixtureSelectionTests(unittest.TestCase):
    def test_empty_input_preserves_manifest_order(self):
        self.assertEqual(select_fixtures(MANIFEST, ""), ["game-two", "game-one", "game-three"])

    def test_explicit_selection_preserves_requested_order(self):
        self.assertEqual(
            select_fixtures(MANIFEST, " game-three,\tgame-one "), ["game-three", "game-one"]
        )
        self.assertEqual(select_fixtures(MANIFEST, "game-two"), ["game-two"])

    def test_unknown_and_duplicate_ids_fail_without_fallback(self):
        for request, error in (
            ("game-one,game-typo", "unknown fixture ID"),
            ("game-one, game-one", "duplicate fixture ID"),
        ):
            with self.subTest(request=request), self.assertRaisesRegex(ValueError, error):
                select_fixtures(MANIFEST, request)

    def test_malformed_explicit_inputs_fail_without_fallback(self):
        for request in (
            " ", ",game-one", "game-one,", "game-one,,game-two", "Game-One",
            "game-one\n", "game-one; echo extra",
        ):
            with self.subTest(request=request), self.assertRaisesRegex(ValueError, "malformed input"):
                select_fixtures(MANIFEST, request)

    def test_bad_manifests_fail_for_explicit_and_default_selection(self):
        for manifest, error in (
            ([], "nonempty JSON array"),
            ({}, "nonempty JSON array"),
            ([{}], "invalid fixture id"),
            ([{"id": "not valid"}], "invalid fixture id"),
            ([{"id": "game-one"}, {"id": "game-one"}], "duplicate fixture id"),
        ):
            for request in ("", "game-one"):
                with self.subTest(manifest=manifest, request=request):
                    with self.assertRaisesRegex(ValueError, error):
                        select_fixtures(manifest, request)

    def test_cli_emits_exact_json_or_fails_without_output(self):
        manifest_ids = [
            entry["id"] for entry in json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
        ]
        self.assertGreaterEqual(len(manifest_ids), 2)
        selected_ids = [manifest_ids[1], manifest_ids[0]]
        selector = MANIFEST_PATH.with_name("select_fixtures.py")
        selected = subprocess.run(
            [sys.executable, str(selector)],
            env=dict(os.environ, REQUESTED_FIXTURE_IDS=",".join(selected_ids)),
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(selected.stdout, json.dumps(selected_ids, separators=(",", ":")) + "\n")
        invalid = subprocess.run(
            [sys.executable, str(selector)],
            env=dict(os.environ, REQUESTED_FIXTURE_IDS=manifest_ids[0] + ","),
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(invalid.returncode, 1)
        self.assertEqual(invalid.stdout, "")
        self.assertIn("malformed input at item 2", invalid.stderr)
