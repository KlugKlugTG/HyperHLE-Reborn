#!/usr/bin/env bash
set -euo pipefail

revision=$1
apk=$2
out="results/$revision"
mkdir -p "$out"
trap 'adb logcat -d -v threadtime > "$out/logcat.txt" || true' EXIT

package='org.hyperhle.reborn.unofficial'
if adb shell pm path "$package" | grep -q '^package:'; then
  adb uninstall "$package"
fi
adb install "$apk"
package=$(adb shell pm list packages org.hyperhle.reborn | tr -d '\r' | sed 's/^package://')
test -n "$package"
component="$package/org.touchhle.android.MainActivity"
app_files="/data/media/0/Android/data/$package/files"
adb shell wm size "$SCREEN_SIZE"
adb shell wm density 240
adb shell input keyevent 82
adb shell am start -W -n "$component"
adb root
adb wait-for-device
for _ in {1..40}; do
  if adb shell test -d "$app_files/HyperHLE_apps"; then break; fi
  sleep 1
done
adb shell test -d "$app_files/HyperHLE_apps"
adb shell am force-stop "$package"
adb push "$RUNNER_TEMP/game.ipa" "$app_files/HyperHLE_apps/game.ipa"
printf '%s\n' game.ipa > "$RUNNER_TEMP/auto-launch.txt"
bundle_id=$(cat "$RUNNER_TEMP/bundle-id")
printf '%s: --no-error-popup --overlay=off --print-fps %s\n' "$bundle_id" "${GUEST_OPTIONS:-}" > "$RUNNER_TEMP/options.txt"
adb push "$RUNNER_TEMP/auto-launch.txt" "$app_files/HyperHLE_auto_launch.txt"
adb push "$RUNNER_TEMP/options.txt" "$app_files/HyperHLE_options.txt"
adb shell restorecon -R "$app_files"
adb logcat -c
adb shell am start -W -n "$component"

aspect=1.5
case "$GAME:$revision" in
  hill-climb-early:*) steps=(--step '5:-' --step '23:-' --step '6:-') ;;
  hill-climb:before) steps=(--step '5:-' --step '18:-' --step '8:-') ;;
  hill-climb:after) steps=(--step '5:-' --step '18:0.81,0.74' --step '6:0.81,0.74' --step '6:0.81,0.74' --step '4:-') ;;
  rollercoaster:*) steps=(--step '8:0.5,0.5' --step '65:0.78,0.59' --step '8:0.78,0.60' --step '8:-') ;;
  wispin:*) steps=(--step '8:-' --step '17:0.69,0.48' --step '8:-') ;;
  floe:*) aspect=0.666666666666667; steps=(--step '8:-' --step '18:0.70,0.48' --step '9:-') ;;
  angry-birds-hd:*) aspect=1.333333333333333; steps=(--step '8:-' --step '23:0.50,0.55' --step '12:-') ;;
  thor:*) steps=(--step '12:-' --step '23:0.041,0.055' --step '9:-') ;;
esac
python3 dev-scripts/ai-tap-sequence.py --android "$package" --out "$out" --viewport-aspect "$aspect" \
  "${steps[@]}" --final-wait 6 | tee "$out/driver.log"
adb logcat -d -s 'SDL/APP:*' > "$out/emulator.log"
adb shell dumpsys SurfaceFlinger > "$out/surfaceflinger.txt"
adb shell wm size > "$out/surface.txt"
adb shell dumpsys window displays | grep -E 'mCurrentFocus|mDisplayRotation|DisplayInfo|mDisplayFrames|appBounds' >> "$out/surface.txt"
grep -m5 -F "$bundle_id" "$out/emulator.log"
grep -m1 -F 'presentRenderbuffer:] first call' "$out/emulator.log"
grep -E 'Driver info:|device family is chosen|RBSIZE-DIAG|PRESENT-GEOM|ROTATION-DIAG|TOUCH-(DIAG|TARGET|END)' \
  "$out/emulator.log" | awk '!seen[substr($0, index($0, "HyperHLE"))]++' | head -45 || true

python3 - "$out" "$GAME" "$revision" <<'PY'
from pathlib import Path
from PIL import Image, ImageChops
import sys

out, game, revision = sys.argv[1:]
out = Path(out)
before_tap = Image.open(out / "step01.png").convert("RGB")
after_tap = Image.open(out / "final.png").convert("RGB")
for im in (before_tap, after_tap):
    assert max(high for _, high in im.getextrema()) > 48, f"Black screen in {out}"
if game == "hill-climb":
    width, height = after_tap.size
    assert (width > height) == (revision == "after"), f"Unexpected display rotation in {out}: {after_tap.size}"
if game != "hill-climb-early" and (game != "hill-climb" or revision == "after"):
    assert "TOUCH-END" in (out / "emulator.log").read_text(errors="replace"), "Tap did not reach the guest"
    if before_tap.size == after_tap.size:
        assert ImageChops.difference(before_tap, after_tap).getbbox(), "Capture is unchanged after taps"
PY
