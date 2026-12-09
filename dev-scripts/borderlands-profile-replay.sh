#!/bin/bash
set -euo pipefail

mkdir -p results
pulseaudio --start --exit-idle-time=-1
pactl load-module module-null-sink sink_name=game
export ALSOFT_DRIVERS=pulse PULSE_SINK=game
parecord --device=game.monitor --raw --rate=22050 --format=s16le --channels=2 game.pcm &
recorder=$!
trap 'kill "$recorder" 2>/dev/null || true' EXIT

exe=emulator/HyperHLE
if [[ ! -x "$exe" ]]; then
  exe=emulator/touchHLE
fi
python3 -u dev-scripts/ai-tap-sequence.py game.ipa --exe "$exe" \
  --cwd emulator --out results \
  --step '3:-' --step '10:-' --step '15:-' --step '20:-' \
  --step '23:0.75,0.715' --step '5:-' --step '4:0.565,0.581' --step '8:-' \
  --final-wait 12 --require-frame-content --require-eagl-frames \
  --require-touch-delivery \
  -- --no-error-popup --overlay=off > results/driver.log 2>&1 &
driver=$!

wait_for_capture() {
  until grep -q "$1" results/driver.log; do
    kill -0 "$driver" 2>/dev/null || return 1
    sleep 0.25
  done
}

if wait_for_capture 'step 5: screenshot' &&
   grep -q 'UIAlertView: hosting the text field' results/emulator.log; then
  xdotool type --clearmodifiers --delay 120 'CIProfile'
fi
status=0
wait "$driver" || status=$?
kill "$recorder" 2>/dev/null || true
wait "$recorder" || true
python3 -c 'from array import array; from pathlib import Path; a = array("h", Path("game.pcm").read_bytes()); print(f"Audio peak {max(map(abs, a), default=0)}, duration {len(a)/44100:.1f}s")' | tee results/audio.txt
cat results/driver.log
echo "Tap sequence exited with $status" | tee results/status.txt

if grep -q 'MSGTRACE.*_touchHLE_textAlertButtonTapped:' results/emulator.log; then
  find emulator -path '*_sandbox/*' -type f -printf '%P\t%s\n' > results/sandbox-files.txt
  mkdir -p results/relaunch
  status=0
  python3 -u dev-scripts/ai-tap-sequence.py game.ipa --exe "$exe" \
    --cwd emulator --out results/relaunch --step '10:-' --step '22:-' --step '42:-' \
    --final-wait 7 --require-eagl-frames --require-frame-content \
    -- --no-error-popup --overlay=off > results/relaunch/driver.log 2>&1 || status=$?
  cat results/relaunch/driver.log
  echo "Relaunch tap sequence exited with $status" >> results/status.txt
fi
