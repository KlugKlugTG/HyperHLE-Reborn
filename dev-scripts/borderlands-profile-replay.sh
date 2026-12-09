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
  --step '23:0.75,0.715' --step '5:-' --step '4:-' --step '8:-' \
  --final-wait 8 --require-frame-content --require-eagl-frames \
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
  if wait_for_capture 'step 6: screenshot'; then
    xdotool key --clearmodifiers Return
  fi
fi
status=0
wait "$driver" || status=$?
kill "$recorder" 2>/dev/null || true
wait "$recorder" || true
python3 -c 'from array import array; from pathlib import Path; a = array("h", Path("game.pcm").read_bytes()); print(f"Audio peak {max(map(abs, a), default=0)}, duration {len(a)/44100:.1f}s")' | tee results/audio.txt
cat results/driver.log
echo "Tap sequence exited with $status" | tee results/status.txt
