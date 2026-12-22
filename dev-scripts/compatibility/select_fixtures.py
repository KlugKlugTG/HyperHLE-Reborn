"""Select compatibility fixture IDs and emit the GitHub Actions job matrix."""

import json
import os
from pathlib import Path
import re
import sys


MANIFEST_PATH = Path(__file__).with_name("games.json")
FIXTURE_ID = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")


def select_fixtures(manifest, requested_ids):
    if not isinstance(manifest, list) or not manifest:
        raise ValueError("fixture manifest must be a nonempty JSON array")

    known = {}
    for index, entry in enumerate(manifest):
        fixture_id = entry.get("id") if isinstance(entry, dict) else None
        if not isinstance(fixture_id, str) or not FIXTURE_ID.fullmatch(fixture_id):
            raise ValueError(f"invalid fixture id at manifest index {index}")
        if fixture_id in known:
            raise ValueError(f"duplicate fixture id in manifest: {fixture_id}")
        known[fixture_id] = None

    if requested_ids == "":
        return list(known)

    chosen = {}
    for index, raw_id in enumerate(requested_ids.split(","), start=1):
        fixture_id = raw_id.strip(" \t")
        if not FIXTURE_ID.fullmatch(fixture_id):
            raise ValueError(f"malformed input at item {index}; expected a fixture ID")
        if fixture_id not in known:
            raise ValueError(f"unknown fixture ID at item {index}: {fixture_id[:80]}")
        if fixture_id in chosen:
            raise ValueError(f"duplicate fixture ID at item {index}: {fixture_id}")
        chosen[fixture_id] = None

    return list(chosen)


def main():
    try:
        manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
        selected = select_fixtures(manifest, os.environ.get("REQUESTED_FIXTURE_IDS", ""))
    except (OSError, ValueError) as exc:
        print(f"Could not select compatibility fixtures: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(selected, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
