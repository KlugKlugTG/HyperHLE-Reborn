#!/usr/bin/env bash
set -euo pipefail

trap 'adb logcat -d -v threadtime > results/logcat.txt || true' EXIT
adb install HyperHLE-Reborn.apk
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
python3 dev-scripts/ai-tap-sequence.py --android "$package" --out results \
  --step '6:-' --step '8:-' --step '12:-' --step '14:-' --final-wait 6
adb logcat -d -s 'SDL/APP:*' > results/emulator.log
adb shell wm size > results/surface.txt
adb shell dumpsys window displays | grep -E 'mCurrentFocus|mDisplayRotation|DisplayInfo|mDisplayFrames|appBounds' >> results/surface.txt
grep -F "$bundle_id" results/emulator.log | head -5
grep -m1 -F 'presentRenderbuffer:] first call' results/emulator.log
grep -E 'Driver info:|device family is chosen|RBSIZE-DIAG|PRESENT-GEOM|ROTATION-DIAG.*glViewport|PRESENT-ROUTE' \
  results/emulator.log | awk '!seen[substr($0, index($0, "HyperHLE"))]++' | head -45 || true
