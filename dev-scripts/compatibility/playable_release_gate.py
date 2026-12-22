#!/usr/bin/env python3
"""Opt-in mechanical checks for one exact-fixture release evidence batch."""

import argparse
import json
from pathlib import Path
import re

PIN_FIELDS = {"bundle_id", "version", "build", "sha256"}
FIXTURE_ID = re.compile(r"[a-z0-9][a-z0-9_-]*")
SHA256 = re.compile(r"[0-9a-f]{64}")
STAGES = {"menu", "in_game", "after_input"}


class Blocked(ValueError):
    """An input was absent, inconsistent or insufficient for review."""


def unique_object(pairs):
    data = {}
    for key, value in pairs:
        if key in data:
            raise Blocked("duplicate JSON key")
        data[key] = value
    return data


def read_json(path):
    with path.open(encoding="utf-8") as stream:
        return json.load(stream, object_pairs_hook=unique_object)


def check_plan(plan):
    if not isinstance(plan, dict) or not plan:
        raise Blocked("expected a nonempty trusted exact-fixture plan")
    for fixture_id, pins in plan.items():
        if not isinstance(fixture_id, str) or not FIXTURE_ID.fullmatch(fixture_id):
            raise Blocked("invalid fixture ID")
        if (
            not isinstance(pins, dict)
            or set(pins) != PIN_FIELDS
            or any(not isinstance(v, str) or not v.strip() for v in pins.values())
            or not SHA256.fullmatch(pins["sha256"])
        ):
            raise Blocked(f"{fixture_id}: require bundle ID, version, build and SHA-256 pins")


def check_identity(fixture_id, pins, report):
    if (
        not isinstance(report, dict)
        or report.get("status") != "matched"
        or report.get("expected") != pins
        or report.get("identity") != pins
        or report.get("mismatches") != {}
    ):
        raise Blocked(f"{fixture_id}: identity did not match every trusted pin")


def check_evidence(fixture_id, pins, entry):
    if not isinstance(entry, dict):
        raise Blocked(f"{fixture_id}: invalid evidence record")
    check_identity(fixture_id, pins, entry.get("identity_report"))
    result = entry.get("result")
    if not isinstance(result, dict) or result.get("status") != "observed":
        raise Blocked(f"{fixture_id}: no observation (skips and failures are not evidence)")
    if result.get("id") != fixture_id or result.get("sha256") != pins["sha256"]:
        raise Blocked(f"{fixture_id}: observation does not bind to the exact fixture")
    metrics = result.get("metrics")
    signals = result.get("visual_signals")
    tap_exit = result.get("tap_exit")
    if (
        type(tap_exit) is not int or tap_exit != 0
        or not isinstance(metrics, dict)
        or metrics.get("window_found") is not True
        or "emulator_exit_before_cleanup" not in metrics
        or metrics["emulator_exit_before_cleanup"] is not None
        or result.get("visual_outcome") != "Probe completed"
        or signals != ["launched"]
    ):
        raise Blocked(f"{fixture_id}: visual probe incomplete, exited or failed")
    # The future trusted adapter attests to the options it actually required.
    if entry.get("required_checks") != {
        "touch_delivery": True, "frame_content": True, "frame_change": True
    } or any(type(v) is not bool for v in entry["required_checks"].values()):
        raise Blocked(f"{fixture_id}: strict touch and frame checks were not enabled")
    frames = result.get("frames")
    stages = entry.get("review_frames")
    if (
        not isinstance(stages, dict) or set(stages) != STAGES
        or any(not isinstance(v, str) or not re.fullmatch(r"(step[0-9]+|final)\.png", v)
               for v in stages.values())
        or len(set(stages.values())) != len(STAGES)
        or not isinstance(frames, list)
        or any(not isinstance(frame, dict) or not isinstance(frame.get("name"), str)
               for frame in frames)
    ):
        raise Blocked(f"{fixture_id}: three distinct review frame references are required")
    screens = {frame["name"]: frame.get("screen") for frame in frames}
    if len(screens) != len(frames) or any(screens.get(name) != "visible"
                                          for name in stages.values()):
        raise Blocked(f"{fixture_id}: review frame missing, ambiguous or not visible")
    return stages


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="mode", required=True)
    preflight = commands.add_parser("preflight")
    preflight.add_argument("plan", type=Path)
    preflight.add_argument("fixture_id")
    preflight.add_argument("identity_report", type=Path)
    evaluate = commands.add_parser("evaluate")
    evaluate.add_argument("plan", type=Path)
    evaluate.add_argument("evidence", type=Path)
    args = parser.parse_args(argv)
    try:
        plan = read_json(args.plan)
        check_plan(plan)
        if args.mode == "preflight":
            if args.fixture_id not in plan:
                raise Blocked("fixture not selected in the trusted plan")
            check_identity(args.fixture_id, plan[args.fixture_id], read_json(args.identity_report))
            print(json.dumps({"status": "identity-verified", "id": args.fixture_id}))
            return 0
        evidence = read_json(args.evidence)
        if not isinstance(evidence, dict) or evidence.keys() != plan.keys():
            raise Blocked("expected results for exactly the selected fixtures")
        review = {key: check_evidence(key, pins, evidence[key]) for key, pins in plan.items()}
    except (OSError, ValueError, RecursionError) as exc:
        print(json.dumps({"status": "blocked", "reason": str(exc)}))
        return 1
    # A script cannot decide whether a screenshot depicts controllable gameplay.
    print(json.dumps({"status": "awaiting-human-review", "review_frames": review}, sort_keys=True))
    return 3


if __name__ == "__main__":
    raise SystemExit(main())
