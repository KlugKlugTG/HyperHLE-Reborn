#!/bin/bash
set -euo pipefail
for attempt in $(seq 1 48); do
  if gh run download "$EMULATOR_BUILD" --repo "$GITHUB_REPOSITORY" \
    --name HyperHLE_Linux_x86_64 --dir emulator; then
    chmod +x emulator/HyperHLE
    exit 0
  fi
  sleep 20
done
exit 1
