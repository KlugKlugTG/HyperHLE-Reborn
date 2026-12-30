#!/bin/bash
# Profile the generated code: sampled addresses, block map and the code itself
W=$GITHUB_WORKSPACE; o=$W/results/jit; mkdir -p $o $W/cwd-jit; cwd=$W/cwd-jit
for x in HyperHLE_dylibs HyperHLE_fonts HyperHLE_default_options.txt; do ln -sfn $W/$x $cwd/$x; done
export SDL_OPENGL_LIBRARY=$W/libnodraw.so TOUCHHLE_FRAME_TIMES=1 ALSOFT_DRIVERS=null SDL_AUDIODRIVER=dummy JITMAP=$W/jitmap.txt
U="0.5,0.7>0.5,0.4@0.12"
( sleep 23; p=$(pgrep -x HyperHLE | head -1); sudo $PERFEXE record -F 4000 -e cpu-clock -o $W/j.data -t $p -- sleep 9 > /dev/null 2>&1
  sudo $PERFEXE script -i $W/j.data -F ip 2>/dev/null | sort | uniq -c | sort -rn > $o/ips.txt; cp $W/jitmap.txt $o/
  sudo python3 -I ci-tmp/jitdump.py $p $o/ips.txt $o/jitmap.txt > $o/blocks.txt ) &
timeout 100 python3 dev-scripts/ai-tap-sequence.py $W/tom.ipa --exe $W/exe-head/HyperHLE --cwd $cwd --out $o --step 16:- --step 3:0.75,0.93 --step "4:$U" --step "1:$U" --step "1:$U" --step "1:$U" --step "1:$U" --step "1:$U" --final-wait 25 -- --overlay=off 2>&1 | tail -2
wait; wc -l $o/*.txt; gzip $o/jitmap.txt $o/blocks.txt $o/ips.txt
