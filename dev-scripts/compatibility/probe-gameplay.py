"""Capture the start of gameplay and the complete resized SDL window in CI."""

import importlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

compatibility = importlib.import_module("run-game")
display = importlib.import_module("run-display-geometry")
ROOT = compatibility.ROOT


def inspect_symbols(ipa, temp, out):
    addresses = (0x4D5E0, 0x41C80, 0x20B78, 0x22611C, 0x224880, 0x12E1D8, 0x129F0, 0x1DE28)
    with zipfile.ZipFile(ipa) as archive:
        exe = temp / "Thor"
        exe.write_bytes(archive.read("Payload/Thor.app/Thor"))
    result = subprocess.run(["llvm-nm", "-n", "--demangle", str(exe)],
                            text=True, capture_output=True, check=True)
    symbols = [(int(parts[0], 16), parts[2]) for line in result.stdout.splitlines()
               if len(parts := line.split(maxsplit=2)) == 3
               and re.fullmatch(r"[0-9a-f]+", parts[0])]
    with (out / "guest-stack.log").open("w") as report:
        for addr in addresses:
            candidates = [(start, name) for start, name in symbols if start <= addr]
            if candidates:
                start, name = candidates[-1]
                print(f"{addr:#x} {name}+{addr - start:#x}", file=report)
            code = subprocess.run(
                ["llvm-objdump", "--disassemble", "--symbolize-operands",
                 f"--start-address={addr - 96:#x}", f"--stop-address={addr + 40:#x}", str(exe)],
                text=True, capture_output=True, check=False,
            )
            for line in code.stdout.splitlines():
                match = re.match(r"\s*([0-9a-f]+):", line)
                if match and addr - 96 <= int(match[1], 16) <= addr + 40:
                    print(line, file=report)


def main(mode):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Game probes require GitHub Actions.")
    config = json.loads((ROOT / "dev-scripts/compatibility/games.json").read_text())
    title, profile = mode.split("-", 1)
    game = next(game for game in config if game["id"] == title)
    out = ROOT / "results"
    out.mkdir()
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as path:
        temp = Path(path)
        if title == "thor":
            game["parallel_download"] = True
        with (out / "download.log").open("w") as log:
            ipa, url, sha = compatibility.download(game, temp, log)
        (out / "fixture.json").write_text(json.dumps({"url": url, "sha256": sha}) + "\n")
        if title == "thor":
            inspect_symbols(ipa, temp, out)
            result = display.capture(
                out, temp, ipa, mode,
                ["3:-", "23:0.50,0.318", "4:-", "9:-", "25:-", "38:-", "14:-"],
                ["--device-family=iphone-" + profile],
                flags={"TOUCHHLE_TRACE_OPEN": "1", "TOUCHHLE_STALL_DIAG": "1"},
                checks=["--require-touch-delivery", "--require-frame-content"],
            )
        else:
            result = display.capture(
                out, temp, ipa, "resized", game["steps"],
                checks=["--x11-resize", "1000", "750", "--require-touch-delivery",
                        "--require-frame-content"],
            )
    raise SystemExit(result)


if __name__ == "__main__":
    main(sys.argv[1])
