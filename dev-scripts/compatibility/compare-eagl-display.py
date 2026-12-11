#!/usr/bin/env python3
"""Pair the same game scenes captured by the baseline and candidate jobs."""

import json
from pathlib import Path
import shutil
import subprocess

SCENES = [
    ("hill-climb", "windowed", "final.png", "step02.png"),
    ("rollercoaster", "windowed", "final.png", "step02.png"),
    ("wispin", "windowed", "final.png", "final.png"),
    ("wispin", "letterboxed", "final.png", "final.png"),
    ("floe", "windowed", "final.png", "final.png"),
    ("angry-birds-hd", "windowed", "final.png", "final.png"),
    ("thor", "retina", "final.png", "final.png"),
]

out = Path("comparisons")
out.mkdir()
convert = shutil.which("magick") or shutil.which("convert")
print("| Game | Mode | Before | After |")
print("| --- | --- | --- | --- |")
for game, mode, first, second in SCENES:
    left = Path("before") / game / mode / first
    right = Path("after") / game / mode / second
    left_fixture = json.loads((left.parent.parent / "fixture.json").read_text())
    right_fixture = json.loads((right.parent.parent / "fixture.json").read_text())
    assert left_fixture["sha256"] == right_fixture["sha256"], f"{game} IPA changed"
    row = out / f"{game}-{mode}"
    row.mkdir()
    shutil.copyfile(left, row / "before.png")
    shutil.copyfile(right, row / "after.png")
    subprocess.run([
        convert, "(", str(left), "-resize", "480x360>", "-background", "#151515",
        "-gravity", "center", "-extent", "480x390", "-fill", "white",
        "-font", "DejaVu-Sans", "-pointsize", "17", "-gravity", "north",
        "-annotate", "+0+4", "Before", ")", "(", str(right), "-resize", "480x360>",
        "-background", "#151515", "-gravity", "center", "-extent", "480x390",
        "-fill", "white", "-font", "DejaVu-Sans", "-pointsize", "17",
        "-gravity", "north", "-annotate", "+0+4", "After", ")", "+append",
        str(out / f"{game}-{mode}.png"),
    ], check=True)
    print(f"| {game} | {mode} | `{first}` | `{second}` |")

tablet = Path("after/angry-birds-hd")
tablet_output = out / "angry-birds-hd-tablet-touch"
tablet_output.mkdir()
for revision in ("before", "after"):
    fixture = tablet / f"tablet-{revision}-touch"
    for screenshot in ("step00.png", "final.png"):
        shutil.copyfile(fixture / screenshot, tablet_output / f"{revision}-{screenshot}")
