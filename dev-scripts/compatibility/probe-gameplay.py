"""Capture the cutscenes and first interactive level on a GitHub runner."""

import importlib
import json
import os
from pathlib import Path
import sys
import tempfile

compatibility = importlib.import_module("run-game")
display = importlib.import_module("run-display-geometry")
ROOT = compatibility.ROOT


def main(profile, video, shader):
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
        movie_skip = "0.985,0.02" if tablet else "0.965,0.05"
        scene_skip = "0.978,0.03" if tablet else "0.953,0.07"
        steps = ["3:-", f"23:{play}", "4:-"]
        if video == "skip":
            steps += [f"3:{movie_skip}", "6:-", f"15:{scene_skip}"]
        else:
            steps += ["60:-", f"15:{scene_skip}"]
        steps += ["4:-", "5:0.15,0.77>0.24,0.65@1.2", "0.2:-", "4:-", "3:-"]
        opts = ["--device-family=" + profile]
        if shader:
            opts.append("--gles1=gles1_on_gles2")
        result = display.capture(
            out, temp, ipa, profile, steps, opts,
            flags={"TOUCHHLE_TRACE_OPEN": "1"},
            checks=["--require-touch-delivery", "--require-frame-content", "--require-eagl-frames"],
        )
        log = (out / profile / "emulator.log").read_text(errors="replace")
        if log.count("Movie finished callback") < 2 or "Character:SetPosition: 1 " not in log:
            raise SystemExit("THOR did not reach the first 3D scene.")
    raise SystemExit(result)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], "--shader" in sys.argv[3:])
