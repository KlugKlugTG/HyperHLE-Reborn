#!/usr/bin/env python3
"""Compare common UIKit chrome at logical point size. Screens have different content."""
import json
import sys
from collections import Counter
from pathlib import Path

from PIL import Image, ImageDraw

root = Path(sys.argv[1])
out = root / "comparison"
out.mkdir(exist_ok=True)
sources = {"UIKit, June 2013": root / "reference/grouped-left.png",
           "HyperHLE picker": root / "picker/settings.png",
           "HyperHLE on iOS": root / "ios/native-settings.png"}
colors = [(172, 188, 208), (138, 158, 185), (110, 133, 166)]
report = []
panels = []
errors = []
for label, path in sources.items():
    img = Image.open(path).convert("RGB")
    # Locate the 44pt navigation gradient by its three measured colors.
    # This also finds the bar below the safe area of a newer host phone.
    # Use the dominant color across the row to ignore titles and buttons.
    profile = [Counter(img.crop((0, y, img.width, y + 1)).getdata()).most_common(1)[0][0]
               for y in range(img.height // 2)]
    def distance(a, b):
        return max(abs(x - y) for x, y in zip(a, b))
    def error(y, scale):
        return sum(distance(profile[y + round(d * scale)], c)
                   for d, c in zip([10, 22, 32], colors))
    scales = [img.width / 320] if label != "HyperHLE on iOS" else [2, 3]
    best, top, scale = min((error(y, s), y, s) for s in scales
                           for y in range(0, min(round(130 * s), len(profile) - round(44 * s))))
    image = img.resize((round(img.width / scale), round(img.height / scale)), Image.Resampling.LANCZOS)
    bar_y = round(top / scale)
    after_bar = bar_y + 44
    margin = image.crop((1, after_bar + 24, 8, min(after_bar + 230, image.height)))
    bg = Counter(margin.getdata()).most_common(1)[0][0]
    # Find flat cell interiors and measure the leftmost continuous fill.
    inset_votes = []
    for y in range(after_bar + 30, min(after_bar + 330, image.height - 1)):
        row = [image.getpixel((x, y)) for x in range(48)]
        for x in range(4, 30):
            if all(distance(p, (247, 247, 247)) <= 3 for p in row[x:x+6]) and distance(row[x-1], (247, 247, 247)) > 3:
                inset_votes.append(x)
                break
    inset = Counter(inset_votes).most_common(1)[0][0] if inset_votes else None
    # Sample across the unoccupied strip immediately below the bar. Compare
    # the repeat distance separately from the vertical shade at one phase.
    scan = [image.getpixel((x, after_bar + 3))[0] for x in range(32, 160)]
    period = min(range(4, 13), key=lambda n: sum(abs(a-b) for a, b in zip(scan, scan[n:])) / (len(scan)-n))
    y1, y2 = after_bar + 23, min(after_bar + 315, image.height - 2)
    darkening = round(sum(image.getpixel((x, y1))[0] - image.getpixel((x, y2))[0] for x in range(2, 8)) / 6)
    panel = image.crop((0, max(0, bar_y - 20), image.width, min(image.height, bar_y + 440)))
    panels.append((label, panel))
    report.append({"screen": label, "gradient_error_rgb": round(best / 3, 1), "cell_start_pt": inset, "pinstripe_rgb": bg,
                   "stripe_period_pt": period, "margin_darkening": darkening})
    if best / 3 > 12: errors.append(f"{label}: navigation color")
reference = report[0]
for measurement in report[1:]:
    if reference["cell_start_pt"] is None or measurement["cell_start_pt"] is None or abs(measurement["cell_start_pt"] - reference["cell_start_pt"]) > 2:
        errors.append(measurement["screen"] + ": grouped inset")
    if measurement["stripe_period_pt"] != reference["stripe_period_pt"]:
        errors.append(measurement["screen"] + ": pinstripe repeat")
    if abs(measurement["margin_darkening"] - reference["margin_darkening"]) > 5:
        errors.append(measurement["screen"] + ": vertical shading")
    if max(abs(a-b) for a,b in zip(measurement["pinstripe_rgb"], reference["pinstripe_rgb"])) > 12:
        errors.append(measurement["screen"] + ": pinstripe color")
sheet = Image.new("RGB", (sum(im.width for _, im in panels), max(im.height for _, im in panels) + 30), "white")
draw = ImageDraw.Draw(sheet)
x = 0
for label, im in panels:
    draw.text((x + 8, 8), label, fill="black")
    sheet.paste(im, (x, 30))
    x += im.width
sheet.save(out / "settings-side-by-side.png")
(out / "measurements.json").write_text(json.dumps(report, indent=2))
print("| Screen | Mean max-channel error at 3 bar stops | Cell start (pt) | Pinstripe RGB | Repeat (pt) | Darkening |")
print("| --- | ---: | ---: | --- | ---: | ---: |")
for item in report:
    print("| {screen} | {gradient_error_rgb} | {cell_start_pt} | {pinstripe_rgb} | {stripe_period_pt} | {margin_darkening} |".format(**item))
if errors:
    raise SystemExit(", ".join(errors))
