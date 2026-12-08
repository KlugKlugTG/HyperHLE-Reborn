#!/usr/bin/env python3
"""Capture SDL windows, EAGL geometry, and taps for the display fix."""

import importlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

compatibility = importlib.import_module("run-game")
ROOT = compatibility.ROOT
DISPLAY = ["xvfb-run", "-a", "-s", "-screen 0 1280x800x24"]
THOR_STEPS = ["3:-", "7:-", "6:-", "8:-", "12:-"]


def capture(out, temp, ipa, mode, steps, options=(), flags=None, checks=()):
    runtime = temp / mode
    shutil.copytree(ROOT / "emulator", runtime)
    shots = out / mode
    shots.mkdir()
    env = dict(os.environ, ALSOFT_DRIVERS="null", LIBGL_ALWAYS_SOFTWARE="1",
               TOUCHHLE_TRACE_ROTATION="1", TOUCHHLE_TRACE_PRESENT="1",
               TOUCHHLE_TRACE_PRESENT_ROUTE="1", TOUCHHLE_TRACE_FBO="1",
               TOUCHHLE_TRACE_DISPLAY_GEOMETRY="1", TOUCHHLE_TRACE_TOUCHES="1",
               TOUCHHLE_DUMP_LAYER_TREE="1", TOUCHHLE_FRAME_TIMES="1")
    env.update(flags or {})
    command = [
        *DISPLAY, "timeout", "--kill-after=5s", "165s", sys.executable,
        str(ROOT / "dev-scripts/ai-tap-sequence.py"), str(ipa),
        "--exe", str(runtime / "HyperHLE"), "--cwd", str(runtime),
        "--out", str(shots), "--final-wait", "7", *checks,
    ]
    for step in steps:
        command.extend(["--step", step])
    command.extend(["--", "--no-error-popup", "--overlay=off", *options])
    code = compatibility.run_logged(command, shots / "driver.log", env=env)
    print(f"{mode}: tap sequence exited {code}", flush=True)
    for path in runtime.glob("rb_dump_*.ppm"):
        convert = shutil.which("magick") or shutil.which("convert")
        subprocess.run([convert, str(path), "-flip", str(shots / (path.stem + ".png"))],
                       check=True)
    log = shots / "emulator.log"
    if log.exists():
        markers = re.compile(
            r"device family is chosen|UIScreen|GEOMETRY|PRESENT-GEOM|RBSIZE-DIAG|"
            r"(?:First |ROTATION-DIAG )glViewport|FBO-TRACE|renderbufferStorage:fromDrawable: "
            r"|first call \(app reached first frame\)|First present_renderbuffer|"
            r"delivered to UIKit|SDL mouse-down|H\.264 video|DEVICE TYPE|"
            r"EndOfStreamException|FULLSCREEN-DIAG|panicked|Abort"
        )
        unique = set()
        with log.open(errors="replace") as stream, (shots / "geometry.log").open("w") as summary:
            for line in stream:
                if markers.search(line):
                    key = line.partition("] ")[2]
                    if key not in unique:
                        unique.add(key)
                        summary.write(line)
    print((shots / "driver.log").read_text(errors="replace")[-2500:], flush=True)
    return code


def main(game_id, probe):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Game probes require GitHub Actions.")
    game = next(game for game in json.loads((ROOT / "dev-scripts/compatibility/games.json")
                                           .read_text()) if game["id"] == game_id)
    if game_id == "thor":
        game["parallel_download"] = True
    out = ROOT / "results" / game_id
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as temp_dir:
        temp = Path(temp_dir)
        with (out / "download.log").open("w") as stream:
            ipa, url, digest = compatibility.download(game, temp, stream)
        with zipfile.ZipFile(ipa) as archive:
            info = next(name for name in archive.namelist()
                        if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", name))
            plist = plistlib.loads(archive.read(info))
            launch_images = [name for name in archive.namelist()
                             if re.search(r"/Default[^/]*\.(png|jpg)$", name)]
        keys = ("CFBundleIdentifier", "CFBundleVersion", "UIDeviceFamily", "DTSDKName",
                "MinimumOSVersion", "UIInterfaceOrientation", "UISupportedInterfaceOrientations",
                "UISupportedInterfaceOrientations~ipad", "UIRequiredDeviceCapabilities",
                "UIRequiredDeviceCapabilities~iphone")
        metadata = {"url": url, "sha256": digest, "launch_images": launch_images,
                    "plist": {key: plist[key] for key in keys if key in plist}}
        revision = ROOT / "emulator" / "REVISION"
        if revision.exists():
            metadata["emulator_revision"] = revision.read_text().strip()
        (out / "fixture.json").write_text(json.dumps(metadata, indent=2) + "\n")
        print(json.dumps(metadata, indent=2), flush=True)
        visible = ["--require-nonblack-frame"]
        if probe:
            results = [
                capture(out, temp, ipa, "retina", THOR_STEPS, ["--device-family=iphone-4s"]),
                capture(out, temp, ipa, "scale-hack-2", THOR_STEPS, ["--scale-hack=2"]),
                capture(out, temp, ipa, "wide-retina", THOR_STEPS, ["--device-family=iphone-5"]),
            ]
        elif game_id == "thor":
            results = [
                capture(out, temp, ipa, "windowed",
                        ["3:-", "8:-", "5:-", "5:-", "16:0.07,0.10", "5:-"],
                        flags={"TOUCHHLE_TRACE_OPEN": "1"},
                        checks=[*visible, "--require-touch-delivery"]),
                capture(out, temp, ipa, "composited", THOR_STEPS, ["--force-composition"]),
                capture(out, temp, ipa, "ipad", THOR_STEPS, ["--device-family=ipad-2"]),
                capture(out, temp, ipa, "iphone-4s",
                        ["4:-", "8:-", "7:-", "16:0.041,0.055", "4:-"],
                        ["--device-family=iphone-4s"],
                        flags={"TOUCHHLE_TRACE_OPEN": "1"},
                        checks=[*visible, "--require-touch-delivery"]),
            ]
        else:
            steps = game.get("steps", ["3:-", "12:-", "15:-"])
            if any(not step.endswith(":-") for step in steps):
                visible.append("--require-touch-delivery")
            results = [capture(out, temp, ipa, "windowed", steps, checks=visible)]
            if game_id == "wispin":
                results.append(capture(
                    out, temp, ipa, "resized", steps,
                    checks=[*visible, "--x11-resize", "1000", "750"],
                ))
    (out / "exit-codes.json").write_text(json.dumps(results) + "\n")
    if any(results):
        raise SystemExit(1)


if __name__ == "__main__":
    main(sys.argv[1], "--probe" in sys.argv[2:])
