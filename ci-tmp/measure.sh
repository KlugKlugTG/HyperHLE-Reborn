#!/bin/bash
# measure.sh NAME EXE_DIR MODE : MODE nodraw|draw, PERF=1 to profile
W=$GITHUB_WORKSPACE; n=$1; exe=$W/$2/HyperHLE; o=$W/results/$n; mkdir -p $o
cwd=$W/cwd-$n; mkdir -p $cwd; for x in HyperHLE_dylibs HyperHLE_fonts HyperHLE_default_options.txt; do ln -sfn $W/$x $cwd/$x; done
[ "$3" = nodraw ] && export SDL_OPENGL_LIBRARY=$W/libnodraw.so
export TOUCHHLE_FRAME_TIMES=1 ALSOFT_DRIVERS=null SDL_AUDIODRIVER=dummy
U="0.5,0.7>0.5,0.4@0.12"
( sleep 24; p=$(pgrep -x HyperHLE | head -1); a=$(cut -d' ' -f1 /proc/$p/task/$p/schedstat)
  [ -n "$PERF" ] && { sudo $PERFEXE record -F 999 -e cpu-clock -g --call-graph fp -o $o/perf.data -p $p -- sleep 8 >/dev/null 2>&1; } || sleep 8
  b=$(cut -d' ' -f1 /proc/$p/task/$p/schedstat); echo "$n main thread $(( (b-a)/80000000 ))% of a core" ) > $o/cpu.txt 2>&1 &
[ -n "$PERF" ] && ( sleep 2.5; p=$(pgrep -x HyperHLE | head -1); sudo $PERFEXE record -F 999 -e cpu-clock -g --call-graph fp -o $o/load.data -p $p -- sleep 9 >/dev/null 2>&1 ) &
timeout 100 python3 dev-scripts/ai-tap-sequence.py $W/tom.ipa --exe $exe --cwd $cwd --out $o --step 16:- --step 3:0.75,0.93 --step "4:$U" --step "1:$U" --step "1:$U" --step "1:$U" --step "1:$U" --step "1:$U" --final-wait 5 -- --overlay=off 2>&1 | tail -2
wait
{ cat $o/cpu.txt; python3 -I ci-tmp/gp.py 17 $o/emulator.log | cut -d' ' -f2-; python3 -I ci-tmp/tl.py $o/emulator.log | tail -1 | cut -c1-400; grep -aE "^\[.{8,10}\] (Total: .*MarkObj|Shader warmup)" $o/emulator.log | sed 's/FindLive.*MarkObjects/MarkObjects/'; } | tee $o/summary.txt
[ -n "$PERF" ] && for f in perf load; do sudo chmod 644 $o/$f.data; sudo $PERFEXE script -i $o/$f.data -F comm,time,ip,sym,dso 2>/dev/null | c++filt | gzip > $o/$f.txt.gz; done; rm -f $o/*.data
# 1798626233
