#!/usr/bin/env python3
"""Identify an existing, authorized compatibility fixture without extracting it."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import stat
import struct
from xml.parsers.expat import ExpatError
import zipfile
import zlib


PLIST_KEYS = {
    "bundle_id": "CFBundleIdentifier",
    "version": "CFBundleShortVersionString",
    "build": "CFBundleVersion",
}
MAX_ARCHIVE_BYTES = 4 * 1024 * 1024 * 1024
MAX_ZIP_READ_BYTES = 8 * 1024 * 1024
MAX_ZIP_MEMBERS = 50_000
MAX_PLIST_BYTES = 4 * 1024 * 1024
MAX_COMPRESSED_PLIST_BYTES = MAX_PLIST_BYTES + 64 * 1024
UTF8_NAME_FLAG = 1 << 11


class FixtureError(ValueError):
    """An archive has no usable, unambiguous root app identity."""


class BoundedZipReader:
    """Give zipfile a seekable view with no unbounded archive reads."""

    def __init__(self, stream, size):
        self.size = size
        self.stream = stream
        self.seek = stream.seek
        self.tell = stream.tell
        self.seekable = stream.seekable

    def read(self, size=-1):
        if size < 0:
            size = max(0, self.size - self.tell())
        # zipfile reads the central directory in one call. Reject over-budget
        # requests before the stdlib allocates or parses the directory buffer.
        if size > MAX_ZIP_READ_BYTES:
            raise FixtureError("ZIP metadata exceeds read limit")
        return self.stream.read(size)


def read_root_plist(archive):
    entries = archive.infolist()
    if len(entries) > MAX_ZIP_MEMBERS:
        raise FixtureError("ZIP member count exceeds limit")
    apps = set()
    plists = []
    for entry in entries:
        # Use literal ZIP paths. Nested Watch apps and PlugIns are not roots.
        parts = entry.orig_filename.split("/", 2)
        if len(parts) != 3 or parts[0] != "Payload" or not parts[1].endswith(".app"):
            continue
        if parts[1] == ".app" or "\\" in parts[1] or "\0" in entry.orig_filename:
            raise FixtureError("invalid root app path")
        # Python uses CP437 for unflagged bytes; the emulator prefers valid
        # raw UTF-8. Never match an ambiguous unflagged non-ASCII root.
        if not parts[1].isascii() and not (entry.flag_bits & UTF8_NAME_FLAG):
            raise FixtureError("non-ASCII root app path is not marked UTF-8")
        apps.add(parts[1])
        if parts[2] == "Info.plist":
            plists.append(entry)

    if len(apps) != 1:
        raise FixtureError(f"expected one root app bundle, found {len(apps)}")
    if len(plists) != 1:
        raise FixtureError(f"expected one root Info.plist, found {len(plists)}")
    plist_entry = plists[0]
    if plist_entry.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
        raise FixtureError("root Info.plist uses an unsupported compression method")
    if (plist_entry.file_size > MAX_PLIST_BYTES
            or plist_entry.compress_size > MAX_COMPRESSED_PLIST_BYTES):
        raise FixtureError("root Info.plist exceeds size limit")
    with archive.open(plist_entry) as stream:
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


def digest_archive(stream, size):
    stream.seek(0)
    digest = hashlib.sha256()
    remaining = size
    while remaining:
        chunk = stream.read(min(remaining, 1024 * 1024))
        if not chunk:
            raise FixtureError("IPA changed while reading")
        digest.update(chunk)
        remaining -= len(chunk)
    return digest.hexdigest()


def inspect_fixture(path):
    """Inspect a staged, immutable IPA. Validation does not establish trust or licensing."""
    try:
        # Nonblocking open on platforms that support it avoids blocking on a
        # named pipe before the descriptor can be checked for a regular file.
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0))
        with os.fdopen(fd, "rb") as stream:
            before = os.fstat(stream.fileno())
            if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= MAX_ARCHIVE_BYTES:
                raise FixtureError("expected a nonempty regular IPA file no larger than 4 GiB")
            with zipfile.ZipFile(BoundedZipReader(stream, before.st_size)) as archive:
                identity = read_root_plist(archive)
            identity["sha256"] = digest_archive(stream, before.st_size)
            after = os.fstat(stream.fileno())
            if (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (
                    after.st_size, after.st_mtime_ns, after.st_ctime_ns):
                raise FixtureError("IPA changed while reading")
    except FixtureError:
        raise
    except (OSError, EOFError, RuntimeError, ValueError, OverflowError,
            struct.error, zipfile.BadZipFile, zlib.error) as exc:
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
