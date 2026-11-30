#!/usr/bin/env python3
"""Measure original UIKit captures on the runner. Nothing is linked into the app."""
import itertools
import json
import subprocess
import sys
import urllib.request
from collections import Counter
from io import BytesIO
from pathlib import Path

from PIL import Image

out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
table_source = "https://raw.githubusercontent.com/romaonthego/RETableViewManager/72733fa044882a266770df3da60b1b2bae315fb9"
alert_source = "https://raw.githubusercontent.com/Turkcell/AppRater_iOS/5e5abfb01749a5aeff96aad2af1443d89b58983f/ScreenShots/ios6.png"
sources = {"grouped": table_source + "/Screenshot1.png", "controls": table_source + "/Screenshot3.png", "alert": alert_source}
metrics = {}
for name, url in sources.items():
    with urllib.request.urlopen(url, timeout=45) as response:
        original = Image.open(BytesIO(response.read())).convert("RGB")
    if name == "alert":
        original.save(out / "alert.png")
        continue
    # The sample's README displays two 320x568 iPhone screenshots in a
    # 684x568 spread. Normalize Retina images in logical screen points.
    spread = original.resize((684, 568), Image.Resampling.LANCZOS)
    for side, x in [("left", 0), ("right", 364)]:
        title = f"{name}-{side}"
        frame = spread.crop((x, 0, x + 320, 568))
        path = out / (title + ".png")
        frame.save(path)
        colors = [color for color, count in Counter(frame.crop((0, 100, 9, 450)).getdata()).most_common(4)]
        nav = {}
        for y in [20, 21, 22, 30, 40, 41, 42, 43, 44, 52, 61, 62, 63]:
            nav[y] = Counter(frame.crop((3, y, 317, y + 1)).getdata()).most_common(1)[0][0]
        text = subprocess.check_output(["tesseract", path, "stdout", "--psm", "11"], text=True)
        stripes = [list(group) for _, group in itertools.groupby(frame.getpixel((xx, 85)) for xx in range(32))]
        metrics[title] = {"navigation": nav, "margin_colors": colors,
                          "stripe_runs": [(run[0],len(run)) for run in stripes], "text": text.strip()}
        print(title, metrics[title])
(out / "measurements.json").write_text(json.dumps(metrics, indent=2))
(out / "sources.txt").write_text("\n".join(f"{name}  {url}" for name, url in sources.items()) + "\n")
