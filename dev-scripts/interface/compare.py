#!/usr/bin/env python3
"""Compare shared Settings surfaces in sRGB and geometry in logical points."""
import sys
from collections import Counter
from pathlib import Path

from PIL import Image, ImageDraw

root = Path(sys.argv[1])
output = root / "comparison"
output.mkdir(exist_ok=True)
sources = {
    "Apple Settings": (root / "ios/apple-settings.png", 375),
    "HyperHLE on iOS": (root / "ios/native-settings.png", 375),
    "HyperHLE picker": (root / "picker/settings.png", 320),
}
sheet = Image.new("RGB", (sum(w for _, w in sources.values()), 710), "white")
draw = ImageDraw.Draw(sheet)
x = 0
measurements = {}
for label, (path, points) in sources.items():
    image = Image.open(path).convert("RGB")
    scale = image.width / points
    image = image.resize((points, round(image.height / scale)), Image.Resampling.LANCZOS)
    draw.text((x + 8, 8), label, fill="black")
    sheet.paste(image, (x, 34))
    x += points
    # Sample the outside margin and interior of each row. Only flat fills
    # count, so text, separators, icons and antialiased edges do not bias it.
    background, _ = Counter(image.crop((2, 120, 6, image.height - 46)).getdata()).most_common(1)[0]
    margins = []
    for y in range(120, image.height - 52):
        for inset in range(8, 30):
            if image.getpixel((inset - 1, y)) == background and all(
                min(image.getpixel((inset + dx, y))) >= 253 for dx in range(6)
            ):
                margins.append(inset)
                break
    margin = Counter(margins).most_common(1)
    measurements[label] = (background, margin[0][0] if margin else None)
sheet.save(output / "settings-at-one-point.png")
lines = ["| Screen | Grouped background (sRGB) | Leading list inset (pt) |",
         "| --- | --- | --- |"]
for label, (color, inset) in measurements.items():
    lines.append(f"| {label} | #{bytes(color).hex().upper()} | {inset} |")
report = "\n".join(lines)
print(report)
(output / "settings-measurements.md").write_text(report + "\n")
reference, ref_inset = measurements["Apple Settings"]
picker, inset = measurements["HyperHLE picker"]
if max(abs(a - b) for a, b in zip(reference, picker)) > 3:
    raise SystemExit("Grouped background differs from Apple Settings")
if ref_inset is None or inset is None or abs(inset - ref_inset) > 2:
    raise SystemExit("Grouped inset differs from Apple Settings")
