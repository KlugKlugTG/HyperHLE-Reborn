#!/usr/bin/env python3
"""Record launch orientation and live rotation on GitHub Actions."""

import importlib.util
import json
import os
from pathlib import Path
import plistlib
import re
import sys
import tempfile
import zipfile

spec = importlib.util.spec_from_file_location("compatibility_runner", Path(__file__).with_name("run-game.py"))
compatibility = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compatibility)

ROOT = compatibility.ROOT
GAMES = Path(__file__).with_name("games.json")
INTERFACE_NAMES = {0: "Unknown", 1: "Portrait", 2: "UpsideDown", 3: "LandscapeRight", 4: "LandscapeLeft"}
PLIST_ORIENTATION_KEYS = ("UISupportedInterfaceOrientations", "UIInterfaceOrientation")
DISPLAY = ["xvfb-run", "-a", "-s", "-screen 0 1920x1600x24"]
SAMPLE = re.compile(
    r"ORIENTATION-SAMPLE phase=(\w+) input=(\d+) device=(\d+) status=(\d+) "
    r"host=(\S+) transformed=(\w+)"
)


def read_info(ipa):
    with zipfile.ZipFile(ipa) as archive:
        names = [name for name in archive.namelist() if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", name)]
        if len(names) != 1:
            raise ValueError(f"Expected one app Info.plist, found {len(names)}")
        info = plistlib.loads(archive.read(names[0]))
    keys = [key + suffix for key in PLIST_ORIENTATION_KEYS for suffix in ("", "~ipad", "~iphone")]
    keys.extend(("UIDeviceFamily", "MinimumOSVersion", "DTSDKName"))
    return {key: info[key] for key in keys if key in info}


def parse_log(path, exit_code, info):
    samples = []
    family = None
    started = False
    with path.open(errors="replace") as log:
        for line in log:
            match = re.search(r"(\w+) device family is chosen\.", line)
            if match:
                family = match[1]
            started |= "CPU emulation begins now." in line
            match = SAMPLE.search(line)
            if not match:
                continue
            phase, physical_input, device, status, host, transformed = match.groups()
            samples.append({"phase": phase, "input": int(physical_input), "device": int(device),
                            "status": int(status), "host": host, "transformed": transformed == "true"})

    idiom = "~ipad" if family and family.startswith("iPad") else "~iphone"
    declared = declared_orientations(info, idiom)
    for sample in samples:
        name = INTERFACE_NAMES.get(sample["status"], "Unknown")
        sample["matches_plist"] = name in declared if declared else None
    return {"exit": exit_code, "guest_started": started, "family": family, "declared": declared, "samples": samples}


def declared_orientations(info, idiom):
    for key in PLIST_ORIENTATION_KEYS:
        for suffix in (idiom, ""):
            values = info.get(key + suffix)
            if isinstance(values, str):
                values = values.split(",")
            if not isinstance(values, list):
                continue
            names = [value.strip().removeprefix("UIInterfaceOrientation")
                     for value in values if isinstance(value, str)]
            aliases = {"PortraitUpsideDown": "UpsideDown", "Landscape": "LandscapeRight"}
            names = [aliases.get(name, name) for name in names]
            declared = [name for name in names if name in INTERFACE_NAMES.values() and name != "Unknown"]
            if declared:
                return declared
    return []


def observe(ipa, temp, out, result):
    runtime = ROOT / "emulator"
    executable = str(runtime / "touchHLE")
    env = dict(os.environ, ALSOFT_DRIVERS="null", LIBGL_ALWAYS_SOFTWARE="1",
               RUST_BACKTRACE="full", TOUCHHLE_TRACE_HEADLESS_CALLERS="1",
               TOUCHHLE_FRAME_TIMES="1", TOUCHHLE_STALL_DIAG="1", TOUCHHLE_TRACE_OPEN_FAILED="1",
               TOUCHHLE_DIAG_ORIENTATION_SEQUENCE="1", TOUCHHLE_TRACE_PRESENT_ROUTE="1")
    env.pop("GH_TOKEN", None)
    # The old trace queried legacy controllers twice. Keep the baseline
    # behavior intact when observing a binary built before that was removed.
    if os.environ["EMULATOR_RUN_ID"] == os.environ["GITHUB_RUN_ID"]:
        env["TOUCHHLE_TRACE_ROTATION"] = "1"
    for mode in ("headless", "display"):
        options = ["--no-error-popup", "--overlay=off"]
        if mode == "headless":
            command = [*DISPLAY, "timeout", "--kill-after=5s", "45s", executable, str(ipa),
                       "--headless", "--print-fps", *options]
            log = out / "headless.log"
            exit_code = compatibility.run_logged(command, log, cwd=runtime, env=env)
        else:
            shots = out / "shots"
            command = [*DISPLAY, "timeout", "--kill-after=5s", "100s", sys.executable,
                       str(ROOT / "dev-scripts/ai-tap-sequence.py"), str(ipa), "--exe", executable,
                       "--cwd", str(runtime), "--out", str(shots), "--step", "2:-",
                       "--step", "4:-", "--step", "4:-", "--step", "4:-", "--step", "4:-",
                       "--step", "8:-", "--final-wait", "26", "--", *options]
            tool_log = out / "display-driver.log"
            exit_code = compatibility.run_logged(command, tool_log, env=env)
            log = shots / "emulator.log"
            if not log.exists():
                log = tool_log
        compatibility.preserve_internal_log(runtime, out / f"{mode}-internal.log")
        result[mode] = parse_log(log, exit_code, result["plist"])
        print(mode, json.dumps(result[mode]), flush=True)


def describe(probe):
    samples = probe["samples"]
    launch = [sample for sample in samples if sample["phase"] == "launch"]
    if not launch:
        stage = "Guest started" if probe["guest_started"] else "No guest startup"
        return f"{stage}, no UIKit launch sample (exit {probe['exit']})"

    def label(sample):
        name = INTERFACE_NAMES.get(sample["status"], "Unknown")
        return name + {True: " ✓", False: " ✗", None: ""}[sample["matches_plist"]]

    orientations = " → ".join(label(sample) for sample in samples)
    return f"{orientations} ({len(samples) - 1}/4 rotations, exit {probe['exit']})"


def summarize(directory):
    print("Display and strict `--headless` under Xvfb. Rotation inputs are physical "
          "landscape left, landscape right, upside down, then portrait. ✓/✗ compares "
          "status-bar orientation with the applicable Info.plist declaration. Exit 124 "
          "means the strict headless probe reached its time limit.")
    print("\n| Game | Declared orientations | Virtual display | Strict headless |")
    print("|---|---|---|---|")
    selected_games = os.environ.get("GAME_FILTER", "").split(",")
    for game in json.loads(GAMES.read_text()):
        if selected_games != [""] and game["id"] not in selected_games:
            continue
        path = directory / f"orientation-{game['id']}" / "result.json"
        if not path.exists():
            print(f"| {game['name']} | — | Result missing | — |")
            continue
        result = json.loads(path.read_text())
        display = result.get("display")
        headless = result.get("headless")
        detail = result.get("error", "—").replace("|", "/").replace("\n", " ")
        declared = (display or headless or {}).get("declared", [])
        print(f"| {game['name']} | {', '.join(declared) or '—'} | "
              f"{describe(display) if display else detail} | {describe(headless) if headless else '—'} |")


def main(game_id):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Game probes require GitHub Actions.")
    game = next(game for game in json.loads(GAMES.read_text()) if game["id"] == game_id)
    out = ROOT / "results" / game_id
    out.mkdir(parents=True, exist_ok=True)
    result = {"id": game_id, "emulator_run_id": os.environ["EMULATOR_RUN_ID"]}
    try:
        with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as path:
            temp = Path(path)
            with (out / "download.log").open("w") as log:
                try:
                    ipa, source, sha = compatibility.download(game, temp, log)
                    result.update(source=source, ipa_sha256=sha, plist=read_info(ipa))
                except (OSError, ValueError, zipfile.BadZipFile) as error:
                    result["error"] = str(error)
                    raise
            print(json.dumps(result["plist"], indent=2), flush=True)
            observe(ipa, temp, out, result)
    finally:
        print(json.dumps(result, indent=2), flush=True)
        (out / "result.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    if sys.argv[1] == "--summary":
        summarize(Path(sys.argv[2]))
    else:
        main(sys.argv[1])
