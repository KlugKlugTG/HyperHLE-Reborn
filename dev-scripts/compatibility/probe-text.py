"""Inspect the guest's text stream and capture the Retina device profile."""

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


def inspect(ipa, temp, out):
    with zipfile.ZipFile(ipa) as archive, (out / "fixture-text.log").open("w") as report:
        exe = temp / "Thor"
        exe.write_bytes(archive.read("Payload/Thor.app/Thor"))
        for name in sorted(archive.namelist()):
            if re.search(r"/text__[^/]+\.bin$", name, re.I):
                data = archive.read(name)
                print(name, len(data), data[:16].hex(), file=report)
    with (out / "entry-points.log").open("w") as report:
        symbols = subprocess.run(["llvm-nm", "-n", "--demangle", str(exe)],
                                 text=True, capture_output=True, check=False)
        for line in symbols.stdout.splitlines():
            if re.search(
                r"EndOfStream|[lL]ocali[sz]|Stream.*[rR]ead|_f(read|seek|get|open|close)"
                r"|_ungetc|_read|_lseek|_stat|_iconv|_mmap", line
            ):
                print(line, file=report)
        print(symbols.stderr, file=report)
        result = subprocess.run(["llvm-objdump", "--macho", "--indirect-symbols", str(exe)],
                                text=True, capture_output=True, check=False)
        for line in result.stdout.splitlines():
            if re.search(r"_f(read|seek|get|open|close)|_ungetc|_read|_lseek|_stat|_iconv|_mmap", line):
                print(line, file=report)
    with (out / "read-stack.log").open("w") as report:
        for address in (0x10D64C, 0x111390, 0x22A000, 0x22A6A8):
            command = ["llvm-objdump", "--disassemble", "--symbolize-operands",
                       f"--start-address={address - 192:#x}",
                       f"--stop-address={address + 64:#x}", str(exe)]
            result = subprocess.run(command, text=True, capture_output=True, check=False)
            print(f"Frame {address:#x}", file=report)
            for line in result.stdout.splitlines():
                match = re.match(r"\s*([0-9a-f]+):", line)
                if match and address - 192 <= int(match[1], 16) <= address + 64:
                    print(line, file=report)
            print(result.stderr[:512], file=report)


def main(mode):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Game probes require GitHub Actions.")
    temp = Path(os.environ["RUNNER_TEMP"]) / "thor-text"
    temp.mkdir(exist_ok=True)
    out = ROOT / "results" / mode
    out.mkdir(parents=True)
    ipa = temp / "game.ipa"
    if mode == "inspect":
        game = next(g for g in json.loads((ROOT / "dev-scripts/compatibility/games.json")
                                           .read_text()) if g["id"] == "thor")
        game["parallel_download"] = True
        with (out / "download.log").open("w") as log:
            ipa, url, sha = compatibility.download(game, temp, log)
        (out / "fixture.json").write_text(json.dumps({"url": url, "sha256": sha}) + "\n")
        inspect(ipa, temp, out)
    else:
        with tempfile.TemporaryDirectory(dir=temp) as path:
            result = display.capture(
                out, Path(path), ipa, "iphone-4s",
                ["4:-", "8:-", "7:-", "13:0.041,0.055", "4:-"],
                ["--device-family=iphone-4s"], flags={"TOUCHHLE_TRACE_OPEN": "1"},
                checks=["--require-touch-delivery", "--require-frame-content"],
            )
        raise SystemExit(result)


if __name__ == "__main__":
    main(sys.argv[1])
