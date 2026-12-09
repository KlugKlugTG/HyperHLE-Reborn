#!/usr/bin/env bash
set -euo pipefail

mkdir -p android-captures
trap 'adb logcat -d -v threadtime > android-captures/logcat.txt || true' EXIT
adb install HyperHLE-Reborn.apk
package=$(adb shell pm list packages org.hyperhle.reborn | tr -d '\r' | sed 's/^package://')
test -n "$package"
component="$package/org.touchhle.android.MainActivity"
app_files="/data/media/0/Android/data/$package/files"
adb shell wm size 640x960
adb shell wm density 160
adb shell input keyevent 82
adb shell am start -W -n "$component"
adb root
adb wait-for-device
test "$(adb shell id -u | tr -d '\r')" = 0
for _ in {1..45}; do
  if adb shell test -d "$app_files/HyperHLE_apps"; then
    break
  fi
  sleep 1
done
adb shell test -d "$app_files/HyperHLE_apps"
adb shell am force-stop "$package"
adb push "$RUNNER_TEMP/gangstar.ipa" "$app_files/HyperHLE_apps/gangstar.ipa"
printf '%s\n' gangstar.ipa > "$RUNNER_TEMP/auto-launch.txt"
printf '%s\n' 'com.gameloft.gangstar4: --device-family=iphone-3gs --gles-native --no-error-popup --overlay=off --print-fps' \
  > "$RUNNER_TEMP/gangstar-options.txt"
adb push "$RUNNER_TEMP/auto-launch.txt" "$app_files/HyperHLE_auto_launch.txt"
adb push "$RUNNER_TEMP/gangstar-options.txt" "$app_files/HyperHLE_options.txt"
adb shell restorecon -R "$app_files"
adb logcat -c
adb shell am start -W -n "$component"
for wait in 10 20 30 40; do
  sleep "$wait"
  adb exec-out screencap -p > "android-captures/step-$wait.png"
done
adb shell pidof "$package"
adb logcat -d -s 'SDL/APP:*' > android-captures/hyperhle.log
rg -F 'Identifier: com.gameloft.gangstar4' android-captures/hyperhle.log
rg -F 'frame 60 reached' android-captures/hyperhle.log
rg -F 'linked successfully after injecting driver-reported fragment-only varyings' \
  android-captures/hyperhle.log
if rg -i 'link failed:.*(fragment varying vAlpha|input vAlpha)' android-captures/hyperhle.log; then
  exit 1
fi
