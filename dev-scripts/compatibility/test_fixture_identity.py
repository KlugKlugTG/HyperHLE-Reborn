"""Synthetic tests for the actual compatibility fixture identity CLI."""

from contextlib import redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import warnings
import zipfile

import fixture_identity
from fixture_identity import FixtureError, MAX_PLIST_BYTES


SCRIPT = Path(__file__).with_name("fixture_identity.py")
ROOT_PLIST = "Payload/Test App.app/Info.plist"
WATCH_PLIST = "Payload/Test App.app/Watch/Watch.app/Info.plist"
EXTENSION_PLIST = "Payload/Test App.app/PlugIns/Help.appex/Info.plist"
METADATA = {
    "CFBundleIdentifier": "org.example.test-fixture",
    "CFBundleShortVersionString": "1.0.0",
    "CFBundleVersion": "0012",
}
ROOT_XML = plistlib.dumps(METADATA)


class FixtureIdentityTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.ipa = self.directory / "fixture.ipa"

    def make_archive(self, *entries, compression=zipfile.ZIP_DEFLATED):
        with warnings.catch_warnings():
            # Duplicate central directory entries are intentional in one test.
            warnings.filterwarnings("ignore", message="Duplicate name:", category=UserWarning)
            with zipfile.ZipFile(self.ipa, "w", compression=compression) as archive:
                for path, data in entries:
                    archive.writestr(path, data)

    def invoke(self, *args):
        return subprocess.run(
            [sys.executable, str(SCRIPT), str(self.ipa), *args],
            cwd=self.directory,
            capture_output=True,
            text=True,
            check=False,
        )

    def expect_invalid(self, text):
        result = self.invoke()
        self.assertEqual((result.returncode, result.stderr), (2, ""))
        output = json.loads(result.stdout)
        self.assertEqual(output["status"], "invalid")
        self.assertIn(text, output["error"])
        self.assertNotIn("identity", output)

    def test_binary_root_ignores_nested_metadata_and_never_extracts(self):
        self.make_archive(
            (WATCH_PLIST, b"not even a plist"),
            (EXTENSION_PLIST, plistlib.dumps({"CFBundleIdentifier": "other-app"})),
            ("__MACOSX/Payload/Other.app/Info.plist", ROOT_XML),
            (ROOT_PLIST, plistlib.dumps(METADATA, fmt=plistlib.FMT_BINARY)),
        )
        result = self.invoke()
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "observed")
        self.assertEqual(report["expected"], {})
        self.assertEqual(report["mismatches"], {})
        self.assertEqual(report["identity"], {
            "bundle_id": "org.example.test-fixture",
            "version": "1.0.0",
            "build": "0012",
            "sha256": hashlib.sha256(self.ipa.read_bytes()).hexdigest(),
        })
        self.assertEqual(list(self.directory.iterdir()), [self.ipa])

    def test_matches_all_pins_including_uppercase_hash(self):
        self.make_archive((ROOT_PLIST, ROOT_XML))
        digest = hashlib.sha256(self.ipa.read_bytes()).hexdigest()
        result = self.invoke(
            "--expect-bundle-id", "org.example.test-fixture",
            "--expect-version", "1.0.0",
            "--expect-build", "0012",
            "--expect-sha256", digest.upper(),
        )
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "matched")
        self.assertEqual(report["expected"], report["identity"])
        self.assertEqual(report["mismatches"], {})

    def test_reports_all_mismatches_without_coercing_version_or_build(self):
        self.make_archive((ROOT_PLIST, ROOT_XML))
        result = self.invoke(
            "--expect-bundle-id", "org.example.TEST-fixture",
            "--expect-version", "1.0",
            "--expect-build", "12",
            "--expect-sha256", "0" * 64,
        )
        self.assertEqual((result.returncode, result.stderr), (1, ""))
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "mismatch")
        self.assertEqual(set(report["mismatches"]), {"bundle_id", "version", "build", "sha256"})
        self.assertEqual(report["mismatches"]["build"], {"expected": "12", "actual": "0012"})

    def test_asset_change_breaks_hash_pin_even_when_info_is_the_same(self):
        self.make_archive((ROOT_PLIST, ROOT_XML), ("Payload/Test App.app/data", b"old"))
        digest = hashlib.sha256(self.ipa.read_bytes()).hexdigest()
        self.make_archive((ROOT_PLIST, ROOT_XML), ("Payload/Test App.app/data", b"new"))
        result = self.invoke("--expect-bundle-id", METADATA["CFBundleIdentifier"], "--expect-sha256", digest)
        self.assertEqual((result.returncode, result.stderr), (1, ""))
        self.assertEqual(set(json.loads(result.stdout)["mismatches"]), {"sha256"})

    def test_nested_info_cannot_substitute_for_the_root(self):
        self.make_archive((WATCH_PLIST, ROOT_XML), (EXTENSION_PLIST, ROOT_XML))
        self.expect_invalid("expected one root Info.plist, found 0")

    def test_no_root_bundle_for_noncanonical_paths(self):
        self.make_archive(
            ("Info.plist", ROOT_XML),
            ("./" + ROOT_PLIST, ROOT_XML),
            ("Payload/Nested/" + ROOT_PLIST, ROOT_XML),
            ("Payload/Test App.appex/Info.plist", ROOT_XML),
        )
        self.expect_invalid("expected one root app bundle, found 0")

    def test_other_root_bundle_with_no_plist_still_makes_ipa_ambiguous(self):
        self.make_archive((ROOT_PLIST, ROOT_XML), ("Payload/Other.app/", b""))
        self.expect_invalid("expected one root app bundle, found 2")

    def test_duplicate_root_plist_is_ambiguous(self):
        self.make_archive((ROOT_PLIST, ROOT_XML), (ROOT_PLIST, ROOT_XML))
        self.expect_invalid("expected one root Info.plist, found 2")

    def test_missing_nonstring_or_blank_field_is_invalid(self):
        cases = [
            ({key: value for key, value in METADATA.items() if key != "CFBundleShortVersionString"},
             "CFBundleShortVersionString"),
            (dict(METADATA, CFBundleVersion=12), "CFBundleVersion"),
            (dict(METADATA, CFBundleIdentifier=" "), "CFBundleIdentifier"),
        ]
        for plist, missing_key in cases:
            with self.subTest(key=missing_key):
                self.make_archive((ROOT_PLIST, plistlib.dumps(plist)))
                self.expect_invalid(missing_key)

    def test_malformed_or_nondictionary_plist_is_invalid(self):
        for plist, error in [(b"<plist><dict>", "invalid"), (plistlib.dumps([]), "dictionary")]:
            with self.subTest(error=error):
                self.make_archive((ROOT_PLIST, plist))
                self.expect_invalid(error)

    def test_oversized_root_plist_is_invalid(self):
        self.make_archive((ROOT_PLIST, b"x" * (MAX_PLIST_BYTES + 1)))
        self.expect_invalid("exceeds size limit")

    def test_stored_plist_under_flagged_utf8_root_is_supported(self):
        self.make_archive(("Payload/Café.app/Info.plist", ROOT_XML), compression=zipfile.ZIP_STORED)
        result = self.invoke()
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        self.assertEqual(json.loads(result.stdout)["identity"]["bundle_id"], METADATA["CFBundleIdentifier"])

    def test_unflagged_nonascii_root_is_ambiguous(self):
        class Directory:
            def infolist(self):
                return [zipfile.ZipInfo("Payload/Café.app/Info.plist")]

        with self.assertRaisesRegex(FixtureError, "not marked UTF-8"):
            fixture_identity.read_root_plist(Directory())

    def test_nonstandard_root_plist_compression_is_rejected(self):
        self.make_archive((ROOT_PLIST, ROOT_XML), compression=zipfile.ZIP_BZIP2)
        self.expect_invalid("unsupported compression method")

    def test_metadata_read_and_member_count_limits(self):
        files = [(f"Payload/Test App.app/Assets/{index:04}.png", b"") for index in range(24)]
        self.make_archive((ROOT_PLIST, ROOT_XML), *files)
        limits = (
            ("MAX_ZIP_READ_BYTES", 1024, "ZIP metadata exceeds read limit"),
            ("MAX_ZIP_MEMBERS", 24, "ZIP member count exceeds limit"),
            ("MAX_COMPRESSED_PLIST_BYTES", 1, "root Info.plist exceeds size limit"),
        )
        for constant, limit, message in limits:
            with (self.subTest(limit=constant), patch.object(fixture_identity, constant, limit),
                  self.assertRaisesRegex(FixtureError, message)):
                fixture_identity.inspect_fixture(self.ipa)

    def test_bad_filename_codec_is_invalid_not_mismatch(self):
        self.make_archive((ROOT_PLIST, ROOT_XML))
        output = io.StringIO()
        decode_error = UnicodeDecodeError("utf-8", b"\xff", 0, 1, "invalid name")
        with (patch.object(fixture_identity.zipfile, "ZipFile", side_effect=decode_error),
              redirect_stdout(output)):
            self.assertEqual(fixture_identity.main([str(self.ipa)]), 2)
        self.assertEqual(json.loads(output.getvalue())["status"], "invalid")

    def test_broken_or_missing_archive_is_invalid(self):
        self.expect_invalid("could not read IPA")
        self.ipa.write_text("not a ZIP archive")
        self.expect_invalid("could not read IPA")

    def test_malformed_digest_pin_is_a_usage_error(self):
        result = self.invoke("--expect-sha256", "xyz")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn("exactly 64 hexadecimal digits", result.stderr)


if __name__ == "__main__":
    unittest.main()
