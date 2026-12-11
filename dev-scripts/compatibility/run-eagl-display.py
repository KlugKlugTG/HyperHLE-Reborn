#!/usr/bin/env python3
"""Capture guest EAGL geometry and the host window on the Actions runner."""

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
DISPLAY = ["xvfb-run", "-a", "-s", "-screen 0 1280x1024x24"]
TARGETS = {
    "hill-climb": {
        "url": "https://archive.org/download/seychells-big-mega-.ipa-collection-ios-apps-and-games/iPad%204th%20gen%20Black%20A1460%20Wi-Fi%20+%20Cellular%2032GB%20iOS%207.1.1%20Apps%20.ipa%20Collection/Cracked/com.fingersoft.hillclimbracing-iOS4.3-(Clutch-2.0.4).ipa",
    },
    "rollercoaster": {
        "url": "https://archive.org/download/Over700iOSGames/3D%20Rollercoaster%20Rush%20-%20New%20York.ipa",
    },
}
TRACE_MARKERS = re.compile(
    r"device family is chosen|UIScreen|PRESENT-GEOM|RBSIZE-DIAG|glViewport|glScissor|"
    r"FBO-TRACE|renderbufferStorage:fromDrawable:|FULLSCREEN-DIAG|PRESENT-ROUTE|"
    r"first call \(app reached first frame\)|First present_renderbuffer|"
    r"TOUCH-(?:DIAG|END|TARGET)|TOUCHHLE_TRACE_TOUCH_REMAP:|SDL mouse-down|EAGL presenter|panicked|FATAL SIGNAL"
)


def scenarios(game_id, game):
    observe = ["4:-", "8:-", "12:-", "10:-"]
    if game_id == "hill-climb":
        return [("windowed", ["4:-", "8:-", "12:0.81,0.74", "6:0.81,0.74", "6:0.81,0.74", "3:-", "3:-"],
                 [], True)]
    if game_id == "rollercoaster":
        return [("windowed", ["4:-", "8:-", "18:0.78,0.59", "6:0.78,0.60", "6:-"], [], True)]
    if game_id == "thor":
        return [("retina", ["4:-", "8:-", "7:-", "16:0.041,0.055", "4:-"],
                 ["--device-family=iphone-4s"], True)]
    if game_id == "wispin":
        # The 480x320 game fits into a centered 1280x853 viewport in Xvfb.
        fullscreen = ["5:-", "20:0.69,0.483", "5:-", "10:-"]
        return [("windowed", game["steps"], [], True),
                ("letterboxed", fullscreen, ["--fullscreen"], True)]
    if game_id == "angry-birds-hd":
        return [("tablet", ["8:-", "24:0.50,0.55", "6:-"], [], True)]
    return [("windowed", game.get("steps", observe), [], False)]


def capture(out, temp, ipa, mode, steps, options, require_eagl, bundle="emulator"):
    runtime = temp / mode
    shutil.copytree(ROOT / bundle, runtime)
    shots = out / mode
    shots.mkdir()
    readbacks = Path("/tmp/a8run")
    readbacks.mkdir(exist_ok=True)
    env = dict(os.environ, TOUCHHLE_DUMP_READBACK="1", TOUCHHLE_TRACE_TOUCH_REMAP="1", ALSOFT_DRIVERS="null", LIBGL_ALWAYS_SOFTWARE="1",
               TOUCHHLE_TRACE_ROTATION="1", TOUCHHLE_TRACE_PRESENT="1",
               TOUCHHLE_TRACE_PRESENT_ROUTE="1", TOUCHHLE_TRACE_FBO="1",
               TOUCHHLE_TRACE_TOUCHES="1", TOUCHHLE_DUMP_LAYER_TREE="1",
               TOUCHHLE_FRAME_TIMES="1")
    command = [*DISPLAY, "timeout", "--kill-after=5s", "180s", sys.executable,
               str(ROOT / "dev-scripts/ai-tap-sequence.py"), str(ipa),
               "--exe", str(runtime / "HyperHLE"), "--cwd", str(runtime),
               "--out", str(shots), "--final-wait", "7", "--require-frame-content"]
    if require_eagl:
        command.append("--require-eagl-frames")
    if any(not step.endswith(":-") for step in steps):
        command.append("--require-touch-delivery")
    for step in steps:
        command.extend(["--step", step])
    command.extend(["--", "--no-error-popup", "--overlay=off", *options])
    code = compatibility.run_logged(command, shots / "driver.log", env=env)
    print(f"{mode}: tap sequence exited {code}", flush=True)
    convert = shutil.which("magick") or shutil.which("convert")
    for path in runtime.glob("rb_dump_*.ppm"):
        subprocess.run([convert, str(path), "-flip", str(shots / (path.stem + ".png"))],
                       check=True)
    for path in readbacks.glob("readback_f*.ppm"):
        subprocess.run([convert, str(path), "-flip", str(shots / (path.stem + ".png"))],
                       check=True)
        path.unlink()
    log = shots / "emulator.log"
    if log.exists():
        unique = set()
        with log.open(errors="replace") as stream, (shots / "geometry.log").open("w") as summary:
            for line in stream:
                if TRACE_MARKERS.search(line):
                    key = line.partition("] ")[2]
                    if key not in unique:
                        unique.add(key)
                        summary.write(line)
        with (shots / "geometry.log").open() as stream:
            for index, line in enumerate(stream):
                if index == 65:
                    break
                print(line, end="")
        if code:
            subprocess.run(["tail", "-35", str(log)], check=True)
    print((shots / "driver.log").read_text(errors="replace")[-3000:], flush=True)
    return code


def main(game_id):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Game probes require GitHub Actions.")
    fixtures = {game["id"]: game for game in json.loads(
        (ROOT / "dev-scripts/compatibility/games.json").read_text())}
    game = {**fixtures, **TARGETS}[game_id]
    if game_id in ("thor", "angry-birds-hd"):
        game = dict(game, parallel_download=True)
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
        keys = ("CFBundleIdentifier", "CFBundleVersion", "UIDeviceFamily", "DTSDKName",
                "MinimumOSVersion", "UIInterfaceOrientation", "UISupportedInterfaceOrientations",
                "UISupportedInterfaceOrientations~ipad", "UIRequiredDeviceCapabilities")
        results = {"url": url, "sha256": digest, "baseline_run": os.environ["BASELINE_RUN"],
                   "candidate_run": os.environ["CANDIDATE_RUN"],
                   "plist": {key: plist[key] for key in keys if key in plist}, "captures": {}}
        for mode, steps, options, require_eagl in scenarios(game_id, game):
            for label, bundle in (("before", "baseline-emulator"), ("after", "emulator")):
                capture_id = f"{mode}-{label}"
                code = capture(out, temp, ipa, capture_id, steps, options, require_eagl, bundle)
                results["captures"][capture_id] = {
                    "options": options, "steps": steps, "exit_code": code,
                }
            if all((out / f"{mode}-{label}" / "final.png").exists() for label in ("before", "after")):
                convert = shutil.which("magick") or shutil.which("convert")
                left = out / f"{mode}-before"
                right = out / f"{mode}-after"
                subprocess.run([
                    convert, "-background", "#151515", "-fill", "white",
                    "-font", "DejaVu-Sans", "-pointsize", "16", "-gravity", "center",
                    "(", "label:Before", str(left / "final.png"), "-resize", "520x400>",
                    "-append", ")", "(", "label:After", str(right / "final.png"),
                    "-resize", "520x400>", "-append", ")", "+append", str(out / f"{mode}.png"),
                ], check=True)
        result = json.dumps(results, indent=2)
        print(result, flush=True)
        (out / "fixture.json").write_text(result + "\n")
        return int(any(capture["exit_code"] for capture in results["captures"].values()))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
