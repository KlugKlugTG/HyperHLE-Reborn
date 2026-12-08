"""Trace guest stdio calls on the Thor localisation bundle, in Actions only."""

import importlib
import json
import os
from pathlib import Path
import re
import tempfile

compatibility = importlib.import_module("run-game")
display = importlib.import_module("run-display-geometry")
ROOT = compatibility.ROOT

STEPS = ["4:-", "6:-", "8:-", "12:-"]
TRACE = re.compile(
    r"FILEIO|EndOfStreamException|terminate called|OPEN-DIAG.*text__|"
    r"was recovered by unwinding|Guest received fatal signal"
)


def extract(shots, out):
    log = shots / "emulator.log"
    if not log.exists():
        print(f"no emulator log at {log}", flush=True)
        return
    seen = set()
    kept = []
    total = 0
    for line in log.read_text(errors="replace").splitlines():
        if not TRACE.search(line):
            continue
        total += 1
        body = line.partition("] ")[2]
        if body in seen:
            continue
        seen.add(body)
        kept.append(line)
    (out / "fileio.log").write_text("\n".join(kept[:400]) + "\n")
    print(f"traced log lines: {total}, distinct: {len(kept)}", flush=True)
    for line in kept[:80]:
        print(line[:230], flush=True)


def main():
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("File IO probes require GitHub Actions.")
    games = json.loads((ROOT / "dev-scripts/compatibility/games.json").read_text())
    game = next(entry for entry in games if entry["id"] == "thor")
    game["parallel_download"] = True
    out = ROOT / "results" / "fileio"
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as temp_dir:
        temp = Path(temp_dir)
        with (out / "download.log").open("w") as log:
            ipa, url, digest = compatibility.download(game, temp, log)
        (out / "fixture.json").write_text(json.dumps({"url": url, "sha256": digest}) + "\n")
        display.capture(
            out, temp, ipa, "retina", STEPS, ["--device-family=iphone-4s"],
            flags={"TOUCHHLE_TRACE_FILE_IO": "text__"},
        )
        extract(out / "retina", out)


if __name__ == "__main__":
    main()
