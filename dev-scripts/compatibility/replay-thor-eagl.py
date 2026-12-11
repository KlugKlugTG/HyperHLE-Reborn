#!/usr/bin/env python3

import csv
import importlib
import json
import os
from pathlib import Path
import statistics
import sys
import tempfile

diagnostics = importlib.import_module("run-eagl-display")
root = diagnostics.ROOT
out = root / "results" / "thor"
out.mkdir(parents=True)
game = next(game for game in json.loads(
    (root / "dev-scripts/compatibility/games.json").read_text()) if game["id"] == "thor")
game["parallel_download"] = True
_, steps, options, require_eagl = diagnostics.scenarios("thor", game)[0]
runs = [("before-1", "baseline-emulator"), ("after-1", "emulator"),
        ("after-2", "emulator"), ("before-2", "baseline-emulator")]
results = {}
with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as tmp:
    temp = Path(tmp)
    with (out / "download.log").open("w") as download_log:
        ipa, url, digest = diagnostics.compatibility.download(game, temp, download_log)
    print(f"{url} ({digest})", flush=True)
    for label, binary in runs:
        code = diagnostics.capture(out, temp, ipa, label, steps, options, require_eagl, binary)
        results[label] = {"exit_code": code}
        samples = out / label / "frame-times.csv"
        if samples.exists():
            with samples.open() as stream:
                frames = list(csv.DictReader(stream))
            if frames:
                end = float(frames[-1]["estimated_end_elapsed_seconds"])
                final = [float(frame["interval_ms"]) for frame in frames
                         if float(frame["estimated_end_elapsed_seconds"]) >= end - 8]
                results[label]["final_8s_median_ms"] = statistics.median(final)
                results[label]["final_8s_frames"] = len(final)
        print(f"{label}: {results[label]}", flush=True)
(out / "timing.json").write_text(json.dumps(results, indent=2) + "\n")
sys.exit(int(any(result["exit_code"] for result in results.values())))
