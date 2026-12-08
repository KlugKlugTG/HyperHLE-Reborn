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
    addresses = (0x2A97C, 0x2AAFC, 0x21368, 0x22530, 0xC9210, 0x12E1D8, 0x179310,
                 0x4D5E0, 0x41C80, 0x20B78, 0x129F0, 0x1DE28)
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
            before, after = (256, 256) if addr in (0x2A97C, 0x2AAFC, 0x4D5E0) else (96, 96)
            code = subprocess.run(
                ["llvm-objdump", "--disassemble", "--mattr=+v6,+vfp2", "--symbolize-operands",
                 f"--start-address={addr - before:#x}", f"--stop-address={addr + after:#x}", str(exe)],
                text=True, capture_output=True, check=False,
            )
            for line in code.stdout.splitlines():
                match = re.match(r"\s*([0-9a-f]+):", line)
                if match and addr - before <= int(match[1], 16) <= addr + after:
                    print(line, file=report)
        for command in (["llvm-objdump", "--macho", "--indirect-symbols", str(exe)],
                        ["llvm-nm", "--undefined-only", str(exe)]):
            data = subprocess.check_output(command, text=True, stderr=subprocess.STDOUT)
            print(data, file=report)


def trace_cutscene(out, temp, ipa, mode, device, debug):
    options = ["--device-family=iphone-" + device]
    steps = ["3:-", "23:0.50,0.318", "4:-", "3:0.965,0.05", "3:-", "8:-", "10:-"]
    flags = {"TOUCHHLE_TRACE_OPEN": "1", "TOUCHHLE_STALL_DIAG": "1",
             "TOUCHHLE_TRACE_DYNAMIC_CAST": "1", "TOUCHHLE_TRACE_UDF_REGS": "1"}
    checks = ["--require-touch-delivery", "--require-frame-content"]
    if not debug:
        return display.capture(out, temp, ipa, mode, steps, options, flags=flags, checks=checks)

    with (out / "debugger.log").open("w") as log:
        debugger = subprocess.Popen([
            "gdb-multiarch", "-nx", "-batch", "-ex", "set architecture arm",
            "-ex", "set endian little", "-ex", "set tcp auto-retry on", "-ex",
            "set tcp connect-timeout 40", "-ex", "target remote 127.0.0.1:1234",
            "-ex", "break *0x2a978 if $r1 == 0", "-ex", "continue", "-ex", "info registers",
            "-ex", "x/24wx $sp", "-ex", "x/60i $pc-156", "-ex", "x/16wx $r4",
            "-ex", "x/16wx $r6", "-ex", "x/20wx $r7", "-ex", "x/16wx $r9",
        ], stdout=log, stderr=subprocess.STDOUT)
        try:
            return display.capture(out, temp, ipa, mode, steps, options + ["--gdb=127.0.0.1:1234"],
                                   flags=flags, checks=checks)
        finally:
            if debugger.poll() is None:
                debugger.kill()
            debugger.wait()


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
            device, variant = profile.split("-", 1)
            result = trace_cutscene(out, temp, ipa, mode, device, variant == "debug")
        else:
            result = display.capture(
                out, temp, ipa, "resized", game["steps"],
                checks=["--x11-resize", "1000", "750", "--require-touch-delivery",
                        "--require-frame-content"],
            )
    raise SystemExit(result)


if __name__ == "__main__":
    main(sys.argv[1])
