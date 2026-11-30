#!/usr/bin/env bash
# Exercise the installed production simulator app. Historical references are captured separately.
set -euo pipefail
out=$1
mkdir -p "$out"
out=$(cd "$out" && pwd)
runtime=$(xcrun simctl list runtimes --json | jq -r '
    [.runtimes[] | select(.isAvailable and (.identifier | contains(".iOS-")))]
    | sort_by(.version | split(".") | map(tonumber)) | last | .identifier // empty')
test -n "$runtime"
# Select an existing phone supported by this installed runtime.
device=$(xcrun simctl list devices available -j | jq -r --arg rt "$runtime" '
    [.devices[$rt][] | select(.name|startswith("iPhone"))] |
    (map(select(.name|contains("SE")))[0] // .[0]).udid // empty')
test -n "$device"
trap 'xcrun simctl shutdown "$device" || true' EXIT
if ! xcrun simctl list devices booted -j | jq -e --arg id "$device" 'any(.devices[][]; .udid == $id)' >/dev/null; then
    xcrun simctl boot "$device"
fi
xcrun simctl bootstatus "$device" -b
xcrun simctl ui "$device" appearance light
xcrun simctl status_bar "$device" override --time 9:41 --batteryState charged --batteryLevel 100
echo "Host simulator $runtime, device $device" | tee "$out/runtime.txt"
maestro_dir="$RUNNER_TEMP/interface-maestro"
mkdir -p "$maestro_dir"
curl -fsSL --retry 3 -o "$maestro_dir/maestro.zip" \
    https://github.com/mobile-dev-inc/Maestro/releases/download/cli-2.13.0/maestro.zip
unzip -q "$maestro_dir/maestro.zip" -d "$maestro_dir"
maestro="$maestro_dir/maestro/bin/maestro"

app=com.klugklug.hyperhle
xcrun simctl install "$device" build/host-iphonesimulator/Build/Products/Release-iphonesimulator/HyperHLE.app
documents=$(xcrun simctl get_app_container "$device" "$app" data)/Documents/HyperHLE_apps
mkdir -p "$documents"
cp -R tests/TestApp.app "$documents/"
flow="$RUNNER_TEMP/interface-flow.yaml"
cat > "$flow" <<EOF
appId: $app
---
- launchApp
- assertVisible: Library
- assertVisible: Import Game
- takeScreenshot: $out/library
- tapOn: Settings
- assertVisible: Resolution Scale
- waitForAnimationToEnd
- takeScreenshot: $out/native-settings
- tapOn: ".*Network Access.*"
- takeScreenshot: $out/native-settings-toggled
- tapOn: Done
- assertVisible: Library
- tapOn: About
- assertVisible: About
- takeScreenshot: $out/about
- tapOn: Done
- assertVisible: Library
EOF
"$maestro" --device "$device" test "$flow"
for name in library native-settings native-settings-toggled about; do test -s "$out/$name.png"; done
