#!/bin/bash
# cmp.sh NAME URL : run the build before and after the arm64 changes
W=$GITHUB_WORKSPACE; g=$1; curl -fsSL --retry 3 -o $g.ipa "$2" || exit 1
U="0.5,0.7>0.5,0.4@0.12"; S="--step 14:- --step 8:-"; [ $g = tom ] && S="--step 30:- --step 3:0.75,0.93 --step 7:$U --step 2:$U"
for v in $(shuf -e before head); do
  d=$W/cwd-$v; mkdir -p $d; for x in HyperHLE_dylibs HyperHLE_fonts HyperHLE_default_options.txt; do ln -sfn $W/$x $d/$x; done
  TOUCHHLE_FRAME_TIMES=1 ALSOFT_DRIVERS=null SDL_AUDIODRIVER=dummy timeout 90 python3 dev-scripts/ai-tap-sequence.py $g.ipa --exe exe-$v/HyperHLE --cwd $d --out results/$v $S --final-wait 3 -- --overlay=off 2>&1 | tail -1
  echo "$g $v $(python3 -I ci-tmp/gp.py 3 results/$v/emulator.log | cut -d' ' -f2-)" | tee -a results/summary.txt
done
