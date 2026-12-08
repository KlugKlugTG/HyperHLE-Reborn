"""Capture the cutscenes and first interactive level on a GitHub runner."""

import argparse
import importlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

compatibility = importlib.import_module("run-game")
display = importlib.import_module("run-display-geometry")
ROOT = compatibility.ROOT


def run_debugger(temp, log):
    commands = temp / "palette.gdb"
    commands.write_text(r"""
set pagination off
set architecture arm
set endian little
set tcp auto-retry on
set tcp connect-timeout 40
target remote 127.0.0.1:1234
break *0x2b5dac
commands
 silent
 printf "glCurrentPaletteMatrixOES r0=%u lr=%#x\n", $r0, $lr
 disable 1
 enable 4
 continue
end
break *0x2b5e60
commands
 silent
 printf "glMatrixIndexPointerOES size=%u type=%#x stride=%u ptr=%#x lr=%#x\n", $r0, $r1, $r2, $r3, $lr
 disable 2
 continue
end
break *0x2b5ec4
commands
 silent
 printf "glWeightPointerOES size=%u type=%#x stride=%u ptr=%#x lr=%#x\n", $r0, $r1, $r2, $r3, $lr
 disable 3
 continue
end
break *0x2b5e54
commands
 silent
 printf "glLoadMatrixf ptr=%#x lr=%#x\n", $r0, $lr
 x/16fw $r0
 disable 4
 continue
end
disable 4
continue
""")
    return subprocess.Popen(["gdb-multiarch", "-nx", "-batch", "-x", str(commands)],
                            stdout=log, stderr=subprocess.STDOUT)


def main(profile, video, use_heap_option, backend, debug):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Game probes require GitHub Actions.")
    games = json.loads((ROOT / "dev-scripts/compatibility/games.json").read_text())
    game = next(game for game in games if game["id"] == "thor")
    game["parallel_download"] = True
    out = ROOT / "results"
    out.mkdir()
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as path:
        temp = Path(path)
        with (out / "download.log").open("w") as log:
            ipa, url, sha = compatibility.download(game, temp, log)
        revision = (ROOT / "emulator" / "REVISION").read_text().strip()
        (out / "fixture.json").write_text(json.dumps({"url": url, "sha256": sha,
                                                      "emulator_revision": revision}) + "\n")

        tablet = profile.startswith("ipad")
        play = "0.50,0.364" if tablet else "0.50,0.318"
        movie_skip = "0.965,0.11" if tablet else "0.965,0.05"
        scene_skip = "0.953,0.07"
        steps = ["3:-", f"23:{play}", "4:-"]
        if video == "skip":
            steps += [f"3:{movie_skip}", "6:-", f"15:{scene_skip}"]
        else:
            steps += ["60:-", f"15:{scene_skip}"]
        steps += ["4:-", "5:0.15,0.77>0.24,0.65@1.2", "4:-", "3:-"]
        opts = ["--device-family=" + profile]
        if use_heap_option:
            opts.append("--zero-memory-on-alloc")
        if backend:
            opts.append("--gles1=" + backend)
        with (out / "palette-calls.log").open("w") as log:
            debugger = run_debugger(temp, log) if debug else None
            if debug:
                opts.append("--gdb=127.0.0.1:1234")
            try:
                result = display.capture(
                    out, temp, ipa, profile, steps, opts,
                    flags={"TOUCHHLE_TRACE_OPEN": "1"},
                    checks=["--require-touch-delivery", "--require-frame-content",
                            "--require-eagl-frames"],
                )
            finally:
                if debugger and debugger.poll() is None:
                    debugger.kill()
                    debugger.wait()
    raise SystemExit(result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("profile")
    parser.add_argument("video", choices=("skip", "watch"))
    parser.add_argument("--heap-option", action="store_true")
    parser.add_argument("--backend")
    parser.add_argument("--palette-debug", action="store_true")
    args = parser.parse_args()
    main(args.profile, args.video, args.heap_option, args.backend, args.palette_debug)
