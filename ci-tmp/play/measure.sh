#!/bin/bash
# measure.sh NAME EXE_DIR MODE : fresh save, pass the age question, run
W=$GITHUB_WORKSPACE; n=$1; exe=$W/$2/HyperHLE; o=$W/results/$n; mkdir -p $o
cwd=$W/cwd-$n; mkdir -p $cwd; for x in HyperHLE_dylibs HyperHLE_fonts HyperHLE_default_options.txt; do ln -sfn $W/$x $cwd/$x; done
[ "$3" = nodraw ] && export SDL_OPENGL_LIBRARY=$W/libnodraw.so
export TOUCHHLE_FRAME_TIMES=1 ALSOFT_DRIVERS=null SDL_AUDIODRIVER=dummy
U="0.5,0.7>0.5,0.4@0.12"; D="0.5,0.4>0.5,0.7@0.12"; st=(); for i in 1 2 3 4 5 6 7 8 9; do st+=(--step "0.9:$U" --step "0.9:$D"); done
( until grep -qa FRAME-TIMES $o/emulator.log 2>/dev/null; do sleep 0.2; done; sleep 44
  p=$(pgrep -x HyperHLE | head -1); a=$(cut -d' ' -f1 /proc/$p/task/$p/schedstat); t=$(date +%s%N)
  [ -n "$PERF" ] && sudo $PERFEXE record -F 999 -e cpu-clock -g --call-graph fp -o $o/perf.data -p $p -- sleep 10 >/dev/null 2>&1 || sleep 10
  b=$(cut -d' ' -f1 /proc/$p/task/$p/schedstat); echo "$n main thread $(( (b-a)*100/($(date +%s%N)-t) ))% of a core" ) > $o/cpu.txt 2>&1 &
timeout 140 python3 dev-scripts/ai-tap-sequence.py $W/tom.ipa --exe $exe --cwd $cwd --out $o --step "26:0.5,0.45>0.5,0.65@0.3" --step 2:0.5,0.76 --step 6:0.75,0.93 --step 4:- "${st[@]}" --final-wait 2 -- --overlay=off 2>&1 | tail -2
wait
{ cat $o/cpu.txt; python3 -I ci-tmp/gp.py 40 $o/emulator.log | cut -d' ' -f2-; python3 -I ci-tmp/tl.py $o/emulator.log | tail -1 | cut -c1-500; } | tee $o/summary.txt
[ -n "$PERF" ] && { sudo chmod 644 $o/perf.data; sudo $PERFEXE script -i $o/perf.data -F comm,time,ip,sym,dso 2>/dev/null | c++filt | gzip > $o/perf.txt.gz; }; rm -f $o/*.data; true
