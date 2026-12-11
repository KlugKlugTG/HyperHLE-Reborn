#!/usr/bin/env python3
import importlib
import json
import os
from pathlib import Path
import plistlib
import re
import sys
import zipfile

runner = importlib.import_module("run-game")
game_id = sys.argv[1]
fixtures = {game["id"]: game for game in json.loads(
    (runner.ROOT / "dev-scripts/compatibility/games.json").read_text())}
fixtures.update({
    "hill-climb-early": {"url": "https://archive.org/download/com.fingersoft.hillclimbracing-ios4.3-clutch-2.0.4_version1.3.0/com.fingersoft.hillclimbracing-iOS4.3-%28Clutch-2.0.4%29_%28Version1.3.0%29_%2832-Bit%29.ipa"},
    "hill-climb": {"url": "https://archive.org/download/seychells-big-mega-.ipa-collection-ios-apps-and-games/iPad%204th%20gen%20Black%20A1460%20Wi-Fi%20+%20Cellular%2032GB%20iOS%207.1.1%20Apps%20.ipa%20Collection/Cracked/com.fingersoft.hillclimbracing-iOS4.3-(Clutch-2.0.4).ipa"},
    "rollercoaster": {"url": "https://archive.org/download/Over700iOSGames/3D%20Rollercoaster%20Rush%20-%20New%20York.ipa"},
})
if os.environ.get("GITHUB_ACTIONS") != "true":
    raise SystemExit("The Android game capture runs in GitHub Actions.")
fixture = fixtures[game_id]
if game_id in ("thor", "angry-birds-hd"):
    fixture["parallel_download"] = True
out = Path("results")
out.mkdir()
temp = Path(os.environ["RUNNER_TEMP"])
with (out / "download.log").open("w") as log:
    ipa, url, sha = runner.download(fixture, temp, log)
with zipfile.ZipFile(ipa) as archive:
    info = next(name for name in archive.namelist()
                if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", name))
    plist = plistlib.loads(archive.read(info))
keys = ("CFBundleIdentifier", "CFBundleVersion", "UIDeviceFamily", "DTSDKName",
        "MinimumOSVersion", "UIInterfaceOrientation", "UISupportedInterfaceOrientations")
if game_id == "hill-climb":
    import shutil
    import subprocess

    objdump = shutil.which("llvm-objdump") or shutil.which("llvm-objdump-18")
    if objdump:
        macho = temp / "hill-climb"
        with zipfile.ZipFile(ipa) as archive:
            guest = f"{info.removesuffix('Info.plist')}{plist['CFBundleExecutable']}"
            macho.write_bytes(archive.read(guest))
        with (out / "window-setup.txt").open("w") as stream:
            for start, stop in (("0x169730", "0x169810"), ("0x169fb8", "0x16a06c"),
                                ("0x16eba4", "0x16ebdc")):
                subprocess.run([objdump, "--macho", "--arch=armv7", "--disassemble",
                                f"--start-address={start}", f"--stop-address={stop}",
                                str(macho)], stdout=stream, stderr=subprocess.STDOUT)
        # Keep the selected source ranges if this llvm-objdump ignores bounds.
        dump = out / "window-setup.txt"
        if dump.stat().st_size > 50000:
            lines = dump.read_text(errors="replace").splitlines()
            def wanted(line):
                match = re.match(r"\s*([\da-f]{6,8})[:\s]", line)
                if not match:
                    return False
                address = int(match[1], 16)
                return any(lo <= address < hi for lo, hi in (
                    (0x169730, 0x169810), (0x169fb8, 0x16a06c), (0x16eba4, 0x16ebdc),
                ))
            dump.write_text("\n".join(line for line in lines if wanted(line)) + "\n")
metadata = {"url": url, "sha256": sha, "revision": os.environ["GITHUB_SHA"],
            "plist": {key: plist[key] for key in keys if key in plist}}
(out / "fixture.json").write_text(json.dumps(metadata, indent=2) + "\n")
(temp / "bundle-id").write_text(plist["CFBundleIdentifier"] + "\n")
print(json.dumps(metadata, indent=2))
