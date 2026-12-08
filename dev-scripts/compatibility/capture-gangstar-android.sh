#!/usr/bin/env bash
set -euo pipefail

mkdir -p android-captures
trap 'adb logcat -d -v threadtime > android-captures/logcat.txt || true' EXIT
adb install HyperHLE-Reborn.apk
package=$(adb shell pm list packages org.hyperhle.reborn | tr -d '\r' | sed 's/^package://')
test -n "$package"
component="$package/org.touchhle.android.MainActivity"
app_files="/sdcard/Android/data/$package/files"
adb shell wm size 640x960
adb shell wm density 160
adb shell input keyevent 82
adb shell am start -W -n "$component"
for _ in {1..45}; do
  if adb shell run-as "$package" test -d "$app_files"; then
    break
  fi
  sleep 1
done
adb shell am force-stop "$package"
adb shell run-as "$package" mkdir -p "$app_files/HyperHLE_apps"
adb shell -T "run-as $package sh -c 'cat > $app_files/HyperHLE_apps/gangstar.ipa'" \
  < "$RUNNER_TEMP/gangstar.ipa"
printf '%s\n' gangstar.ipa |
  adb shell -T "run-as $package sh -c 'cat > $app_files/HyperHLE_auto_launch.txt'"
printf '%s\n' 'com.gameloft.gangstar4: --device-family=iphone-3gs --gles-native --no-error-popup --overlay=off --print-fps' |
  adb shell -T "run-as $package sh -c 'cat > $app_files/HyperHLE_options.txt'"
adb logcat -c
adb shell am start -W -n "$component"
for wait in 10 20 30 40; do
  sleep "$wait"
  adb exec-out screencap -p > "android-captures/step-$wait.png"
done
adb shell pidof "$package"
adb logcat -d -s 'HyperHLE:*' > android-captures/hyperhle.log
