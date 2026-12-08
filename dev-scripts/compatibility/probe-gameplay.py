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
    addresses = (0x2A75C, 0x2A97C, 0x2AAFC, 0x21368, 0x16A84, 0x4D480, 0x4D5E0,
                 0x4D990, 0x41C80, 0x410B8, 0x4D024)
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
            before, after = (96, 384)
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
        for address, name in symbols:
            if any(key in name for key in ("CharacterManager::", "TriggerManager::", "Trigger::",
                                           "Character::Init", "EntityFactory::", "SceneManager::")):
                print(f"{address:#x} {name}", file=report)


def trace_cutscene(out, temp, ipa, mode, device, variant):
    options = ["--device-family=iphone-" + device]
    steps = ["3:-", "23:0.50,0.318", "4:-", "3:0.965,0.05", "3:-", "8:-", "10:-"]
    flags = {"TOUCHHLE_TRACE_OPEN": "1", "TOUCHHLE_STALL_DIAG": "1",
             "TOUCHHLE_TRACE_DYNAMIC_CAST": "1", "TOUCHHLE_TRACE_UDF_REGS": "1"}
    checks = ["--require-touch-delivery", "--require-frame-content"]
    if variant == "runtime":
        flags.update(TOUCHHLE_TRACE_NULL_READS="1", TOUCHHLE_TRACE_FILE_IO="/scenes/level01e.scn")
    if variant == "no-direct-memory":
        options.append("--disable-direct-memory-access")
    if variant != "debug":
        return display.capture(out, temp, ipa, mode, steps, options, flags=flags, checks=checks)

    with (out / "debugger.log").open("w") as log:
        debugger = subprocess.Popen([
            "gdb-multiarch", "-nx", "-batch", "-ex", "set architecture arm",
            "-ex", "set endian little", "-ex", "set tcp auto-retry on", "-ex",
            "set tcp connect-timeout 40", "-ex", "target remote 127.0.0.1:1234",
            "-ex", "continue", "-ex", "info registers", "-ex", "set $pc = $lr",
            "-ex", "break *0x4d5d0 if $r2 == 0", "-ex", "continue", "-ex", "info registers",
            "-ex", "x/40wx $sp", "-ex", "x/10wx $r7", "-ex", "x/10wx $r4", "-ex", "x/10wx $r5",
        ], stdout=log, stderr=subprocess.STDOUT)
        try:
            return display.capture(out, temp, ipa, mode, steps, options + ["--gdb=127.0.0.1:1234"],
                                   flags=flags, checks=checks)
        finally:
            if debugger.poll() is None:
                debugger.kill()
            debugger.wait()


def verify_scene_reads(out, ipa, mode):
    with zipfile.ZipFile(ipa) as archive:
        scene = archive.read("Payload/Thor.app/scenes/level01e.scn")
    matched = mismatched = 0
    for line in (out / mode / "emulator.log").open():
        match = re.search(r"FILE-IO offset=Some\((\d+)\).*?actual=Ok\((\d+)\) fnv1a=Some\((\d+)\)", line)
        if match is None:
            continue
        offset, length, checksum = map(int, match.groups())
        expected = 2166136261
        for byte in scene[offset:offset + length]:
            expected = ((expected ^ byte) * 16777619) & 0xffffffff
        if offset + length <= len(scene) and expected == checksum:
            matched += 1
        else:
            mismatched += 1
    (out / "scene-reads.json").write_text(json.dumps({"scene_bytes": len(scene), "matching": matched,
                                                      "mismatched": mismatched}) + "\n")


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
            result = trace_cutscene(out, temp, ipa, mode, device, variant)
            if variant == "runtime":
                verify_scene_reads(out, ipa, mode)
        else:
            result = display.capture(
                out, temp, ipa, "resized", game["steps"],
                checks=["--x11-resize", "1000", "750", "--require-touch-delivery",
                        "--require-frame-content"],
            )
    raise SystemExit(result)


if __name__ == "__main__":
    main(sys.argv[1])
