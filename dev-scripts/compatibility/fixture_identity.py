#!/usr/bin/env python3
"""Identify an existing, authorized compatibility fixture without extracting it."""

import argparse
import hashlib
import json
import lzma
from pathlib import Path
import plistlib
import re
from xml.parsers.expat import ExpatError
import zipfile
import zlib


PLIST_KEYS = {
    "bundle_id": "CFBundleIdentifier",
    "version": "CFBundleShortVersionString",
    "build": "CFBundleVersion",
}
MAX_PLIST_BYTES = 4 * 1024 * 1024


class FixtureError(ValueError):
    """An archive has no usable, unambiguous root app identity."""


def read_root_plist(archive):
    apps = set()
    plists = []
    for entry in archive.infolist():
        # Use literal ZIP paths. Nested Watch apps and PlugIns are not roots.
        parts = entry.orig_filename.split("/", 2)
        if len(parts) != 3 or parts[0] != "Payload" or not parts[1].endswith(".app"):
            continue
        if parts[1] == ".app" or "\\" in parts[1] or "\0" in entry.orig_filename:
            raise FixtureError("invalid root app path")
        apps.add(parts[1])
        if parts[2] == "Info.plist":
            plists.append(entry)

    if len(apps) != 1:
        raise FixtureError(f"expected one root app bundle, found {len(apps)}")
    if len(plists) != 1:
        raise FixtureError(f"expected one root Info.plist, found {len(plists)}")
    if plists[0].file_size > MAX_PLIST_BYTES:
        raise FixtureError("root Info.plist exceeds size limit")
    with archive.open(plists[0]) as stream:
        data = stream.read(MAX_PLIST_BYTES + 1)
    if len(data) > MAX_PLIST_BYTES:
        raise FixtureError("root Info.plist exceeds size limit")
    try:
        plist = plistlib.loads(data)
    except (plistlib.InvalidFileException, ExpatError, ValueError, OverflowError, RecursionError) as exc:
        raise FixtureError("invalid root Info.plist") from exc
    if not isinstance(plist, dict):
        raise FixtureError("root Info.plist must contain a dictionary")
    identity = {}
    for field, key in PLIST_KEYS.items():
        value = plist.get(key)
        if not isinstance(value, str) or not value.strip():
            raise FixtureError(f"root Info.plist requires a nonempty string for {key}")
        identity[field] = value
    return identity


def inspect_fixture(path):
    """Return bundle ID, display version, build version and whole-IPA SHA-256."""
    try:
        # Hash the same open file whose central directory and root plist were read.
        with Path(path).open("rb") as stream:
            with zipfile.ZipFile(stream) as archive:
                identity = read_root_plist(archive)
            stream.seek(0)
            identity["sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()
    except (OSError, EOFError, RuntimeError, zipfile.BadZipFile, zlib.error, lzma.LZMAError) as exc:
        raise FixtureError("could not read IPA archive or root Info.plist") from exc
    return identity


def sha256_pin(value):
    if not re.fullmatch(r"[0-9a-fA-F]{64}", value):
        raise argparse.ArgumentTypeError("expected exactly 64 hexadecimal digits")
    return value.lower()


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog="JSON exit status: 0 (observed or matched), 1 (mismatch), 2 (invalid IPA or usage).",
    )
    parser.add_argument("ipa", type=Path)
    parser.add_argument("--expect-bundle-id", help="exact CFBundleIdentifier")
    parser.add_argument("--expect-version", help="exact CFBundleShortVersionString")
    parser.add_argument("--expect-build", help="exact CFBundleVersion")
    parser.add_argument("--expect-sha256", type=sha256_pin, help="SHA-256 of the entire IPA")
    args = parser.parse_args(argv)
    pins = {
        field: getattr(args, f"expect_{field}")
        for field in (*PLIST_KEYS, "sha256")
        if getattr(args, f"expect_{field}") is not None
    }
    try:
        identity = inspect_fixture(args.ipa)
    except FixtureError as exc:
        print(json.dumps({"status": "invalid", "error": str(exc)}))
        return 2

    mismatches = {
        field: {"expected": expected, "actual": identity[field]}
        for field, expected in pins.items()
        if identity[field] != expected
    }
    result = {
        "status": "mismatch" if mismatches else ("matched" if pins else "observed"),
        "identity": identity,
        "expected": pins,
        "mismatches": mismatches,
    }
    print(json.dumps(result, sort_keys=True))
    return 1 if mismatches else 0


if __name__ == "__main__":
    raise SystemExit(main())
