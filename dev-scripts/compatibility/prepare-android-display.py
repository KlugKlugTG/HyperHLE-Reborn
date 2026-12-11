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
    "hill-climb": {"url": "https://archive.org/download/seychells-big-mega-.ipa-collection-ios-apps-and-games/iPad%204th%20gen%20Black%20A1460%20Wi-Fi%20+%20Cellular%2032GB%20iOS%207.1.1%20Apps%20.ipa%20Collection/Cracked/com.fingersoft.hillclimbracing-iOS4.3-(Clutch-2.0.4).ipa"},
    "rollercoaster": {"url": "https://archive.org/download/Over700iOSGames/3D%20Rollercoaster%20Rush%20-%20New%20York.ipa"},
})
if os.environ.get("GITHUB_ACTIONS") != "true":
    raise SystemExit("The Android game capture runs in GitHub Actions.")
fixture = fixtures[game_id]
if game_id == "thor":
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
metadata = {"url": url, "sha256": sha, "revision": os.environ["GITHUB_SHA"],
            "plist": {key: plist[key] for key in keys if key in plist}}
(out / "fixture.json").write_text(json.dumps(metadata, indent=2) + "\n")
(temp / "bundle-id").write_text(plist["CFBundleIdentifier"] + "\n")
print(json.dumps(metadata, indent=2))
