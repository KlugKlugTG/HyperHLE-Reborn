#!/usr/bin/env bash
# Capture SpringBoard, Apple Settings and the installed production simulator app.
set -euo pipefail
out=$1
mkdir -p "$out"
out=$(cd "$out" && pwd)
runtime18() {
    xcrun simctl list runtimes available --json | jq -r '
      [.runtimes[] | select(.identifier | startswith("com.apple.CoreSimulator.SimRuntime.iOS-18-"))]
      | sort_by(.version | split(".") | map(tonumber)) | last | .identifier // empty'
}
runtime=$(runtime18)
if [ -z "$runtime" ]; then
    xcodebuild -downloadPlatform iOS -buildVersion 18.5
    runtime=$(runtime18)
fi
test -n "$runtime"
device=$(xcrun simctl create InterfaceReference com.apple.CoreSimulator.SimDeviceType.iPhone-SE-3rd-generation "$runtime")
trap 'xcrun simctl delete "$device"' EXIT
xcrun simctl boot "$device"
xcrun simctl bootstatus "$device" -b
xcrun simctl ui "$device" appearance light
xcrun simctl status_bar "$device" override --time 9:41 --batteryState charged --batteryLevel 100
echo "Reference runtime $runtime on iPhone SE (3rd generation)" | tee "$out/runtime.txt"
snap() { xcrun simctl io "$device" screenshot "$out/$1.png"; }
snap springboard
xcrun simctl launch "$device" com.apple.Preferences
sleep 3
snap apple-settings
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
- tapOn: Network Access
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
